//! The ONE account-minting writer for CoreSwift-CRM (kanban t_e968e9ad).
//!
//! Two doors mint an account, and both call [`create_account`]:
//!
//!   * the self-serve signup — `POST /api/auth/register` ([`super::handlers::register`]); and
//!   * the machine door — `POST /api/v1/internal/provision-free-account`
//!     ([`crate::tag_provision_handler::handle_provision_free_account`]), reached by FunnelSwift
//!     when a lead is tagged with `CoreSwift — Free`.
//!
//! Before this module the signup core lived inline in `register`, so a second door that minted
//! its own tenant + `tenant_plans` row + user would have been a SECOND writer of the same unit —
//! and the two would drift (one seats a plan, the other forgets; one normalises the address, the
//! other does not; one minted the owner, the other a `member`). The mint is therefore one
//! function, running on the CALLER's connection so it commits with whatever else the caller
//! wrote, and the unit it produces is fixed:
//!
//! ```text
//!   tenants row  +  tenant_plans row for the entry plan  +  the owner `users` row
//!   +  the account's first (default) workspace
//! ```
//!
//! ## The owner's role
//!
//! The role is the signup's own vocabulary: the FIRST user of a workspace owns it, and
//! `register` has always written `owner` for them. `user_role` has no `admin` member
//! (`{agency_admin, client_admin, team_member, user, company_admin, owner, member}`), so
//! "admin" is not a value this schema can store; and the billing gate the in-app upgrade page
//! goes through admits `owner | admin | agency_admin`
//! ([`crate::billing::handlers::is_tenant_billing_owner`]), so `owner` is both the correct
//! vocabulary and the value the upgrade surface accepts.
//!
//! ## The entry plan
//!
//! [`seat_entry_plan`] refuses anything that is not an ACTIVE plan with `price_monthly = 0`, so
//! a minted workspace can never be seated on a paid tier by a mistyped setting — the mint is
//! refused (`422`) instead. CoreSwift's `plans` table carries `price_monthly`
//! (`billing::DEFAULT_PLAN_SLUG` is `free`).

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::errors::AppError;

use super::models::TeamMember;

/// What one mint produced — the owner, the workspace it owns, and whether this call created it.
pub struct CreatedAccount {
    pub user: TeamMember,
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub tenant_slug: String,
    /// `tenants.is_active` is NULLABLE, so this mirrors the column: NULL is reported as unknown,
    /// never invented as `true` (`auth::models::AccountResponse` does the same).
    pub tenant_is_active: Option<bool>,
    /// The first user of a workspace owns it; a later join gets the inviter's role.
    pub is_first_user: bool,
    /// The API key this account was provisioned with, minted INSIDE the same transaction (kanban
    /// t_7863696b). An account is not fully provisioned without one: a rolled-back signup leaves no
    /// key row, and a committed signup always has one. The plaintext rides in memory only for the
    /// registration response; the database keeps the hash and the sealed copy.
    ///
    /// `None` only when this call JOINED a workspace that already held a key (an invite, or the
    /// adoption of a machine-minted sink): the mint is `if_missing`, because an unconditional mint
    /// would hand a freshly invited teammate a brand-new working secret for the whole workspace.
    pub api_key: Option<crate::personal_api_keys::MintedKey>,
}

/// Everything [`create_account`] needs. `email` must ALREADY be normalised
/// (`crate::security::email_addr::normalize`); this function never re-derives it, so the value
/// the dup check reads is the value the INSERT stores.
pub struct MintRequest<'a> {
    pub email: &'a str,
    pub name: &'a str,
    /// A field carrying a real value (non-blank once trimmed) names/slugs the ACCOUNT
    /// explicitly; a field that is `None` or whitespace-only falls back to the signup's own auto
    /// arm — the owner's own name (never `"<owner>'s Workspace"`, David 2026-12-28, kanban
    /// t_e17a40cb), the slug derived from the address (kanban t_2e40c9a5). The two halves are
    /// judged independently, so a custom name survives a missing slug and the other way round.
    pub account_name: Option<&'a str>,
    pub account_slug: Option<&'a str>,
    /// Join an EXISTING workspace (the signup door's invite arm) instead of minting one.
    pub invite_token: Option<&'a str>,
    /// Mint the owner user INTO this existing, machine-minted, zero-user workspace instead of
    /// creating one (the tag door's adoption arm). `None` on every signup.
    pub into_tenant: Option<Uuid>,
    /// The plan the workspace is seated on. Must resolve to an ACTIVE plan with
    /// `price_monthly = 0` or the mint is refused (`422`).
    pub entry_plan_slug: &'a str,
    /// `x-swift-harness` marker, recorded on a tenant this call creates (`tenants.probe_harness`).
    pub harness: Option<&'a str>,
}

/// THE ONE SENTENCE for a second account on one address (David, 2026-12-06, kanban t_3fc9a11a).
///
/// `users.email` has been UNIQUE since migration 002, and `login` resolves a person by address
/// alone — one address, one account, forever. What was missing was the CASE-INSENSITIVE half (an
/// index on `lower(email)`, migration 264) and a sentence a person can act on. Every door that mints
/// a login — the public signup, the machine provisioning door, the team invite, the admin
/// cross-app sync and the automation webhook — answers a taken address with THIS wording, so a
/// customer is never handed a bare 409, a "Duplicate" or a "Database error": they are told to sign
/// in, or to reset the password they may have lost.
pub fn account_exists_refusal() -> String {
    "You already have an account with this email. Sign in, or reset your password.".to_string()
}

/// Does this address already hold a login ANYWHERE on the install, whatever its capitals?
///
/// Case-insensitive because the identity is: the database's backstop is
/// `idx_users_email_lower ON users (lower(email))` (migration 264), and a handler that compared
/// `email = $1` would pass `MReed@…` and then be refused by that index as a 500 instead of a
/// sentence. Run it on the caller's connection so it sees the caller's own transaction.
pub async fn email_holds_account(conn: &mut PgConnection, email: &str) -> Result<bool, AppError> {
    let found = sqlx::query_scalar::<_, String>(
        "SELECT email FROM users WHERE lower(email) = lower($1) LIMIT 1",
    )
    .bind(email)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(found.is_some())
}

/// The owner's name, NUL-free and trimmed — or the ONE refusal every account door shares
/// (kanban t_0ab34bd3).
///
/// Kept out of [`create_account`] so the gate is unit-testable without a database: a whitespace-only
/// name is refused as `AppError::Validation`, which renders as HTTP 422
/// `{"error":true,"message":"name: is required","code":422}`, and the refusal runs BEFORE the
/// first INSERT of the mint. Whitespace is measured the way the database and the signup page see
/// it (`str::trim` — Unicode whitespace), so `""`, `"   "`, `"\t\n "` and `"\u{a0}"` are all
/// refused while `"  Bob  "` becomes `Bob`, which is what `users.name` stores and what the
/// auto-named ACCOUNT label (the owner's own name) is built from.
///
/// A NUL BYTE IS STRIPPED, NOT REFUSED (measured live 2026-11-26 on this app's running binary).
/// A name pasted out of a document or another CRM can carry an invisible control character, and
/// Postgres cannot store a NUL in a text column — so the mint's own `tenants`/`users` INSERTs
/// failed and the whole signup answered `500 {"code":500,"error":true,"message":"Database error"}`
/// with NOTHING created and no field named:
///
/// ```text
/// POST /api/auth/register {"name":"Jo\u0000hn","account_name":"Nul Probe Workspace"} -> 500
/// POST /api/auth/register {"name":"Nulprobe","account_name":"Nul\u0000 Workspace"}   -> 500
/// POST /api/auth/register {"name":"Nulprobe Control","account_name":"Nul Control …"} -> 201
/// ```
///
/// The person is the front door of the business, so the invisible byte is dropped and every
/// character they can see is kept — the same rule `security::free_text` follows on the CRM's
/// other write doors. Both doors inherit it, because this is the ONE account writer.
fn validated_owner_name(name: &str) -> Result<String, AppError> {
    let stripped = crate::security::free_text::strip_nul(name);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("name: is required".to_string()));
    }
    Ok(trimmed.to_string())
}

/// Mint one account — or join one, when `invite_token`/`into_tenant` say so.
///
/// `db` is the pool (the seat-ceiling helpers read it directly, as `register` always did); `conn`
/// is the caller's transaction, so a refusal anywhere rolls the whole mint back.
pub async fn create_account(
    db: &PgPool,
    conn: &mut PgConnection,
    req: MintRequest<'_>,
) -> Result<CreatedAccount, AppError> {
    // ── 0. the owner's name: the ONE gate both doors inherit (kanban t_0ab34bd3) ───────────────
    // `req.name` is bound verbatim to `users.name` (step 2) and interpolated into the workspace
    // label `"<name>'s Workspace"` (tenant_identity), so a name that is only whitespace mints a
    // nameless owner in a workspace called `"   's Workspace"`. The public door's `is_empty()`
    // test let `"   "` and `"\t\n "` straight through, and the machine door
    // (POST /api/v1/internal/provision-free-account) reaches this same function — a guard in one
    // handler would leave the other door open (fleet rule: second-door rule). So the refusal
    // lives HERE, at the ONE account writer, before ANY insert: both doors, and any future
    // caller, inherit it. The trimmed value is what every downstream use reads.
    let owner_name = validated_owner_name(req.name)?;

    // ── 0b. ONE EMAIL = ONE ACCOUNT — the gate every door inherits (David 2026-12-06, t_3fc9a11a) ──
    // The measured failure: a signup that LOOKED failed was retried and the same human ended up with
    // two workspaces, two billing relationships and two empty logins. The database now refuses the
    // second row (`idx_users_email_lower`, migration 264); this is the sentence in front of it, so the
    // person is told how to get in instead of receiving a constraint error.
    //
    // It lives HERE, at the ONE account writer, BEFORE any INSERT — the public signup, the machine
    // provisioning door, the invite join and every future caller answer identically. Case-insensitive
    // on purpose: the address is the identity, and `MReed@…` is `mreed@…` to the person who owns it.
    // The invite arm keeps the same sentence and ADDS why an existing account cannot join a second
    // workspace — the one genuinely different outcome a person needs told.
    if email_holds_account(&mut *conn, req.email).await? {
        let mut refusal = account_exists_refusal();
        if req.invite_token.is_some() {
            refusal.push_str(
                " A person signs in to one CoreSwift workspace at a time, so an existing account \
                 cannot accept a second workspace's invite — sign in to the workspace you already \
                 have, or ask the owner to close that account first.",
            );
        }
        return Err(AppError::Duplicate(refusal));
    }

    // ── 1. the workspace: join an invite, adopt a machine-minted one, or mint a new one ────────
    let (tenant_id, tenant_name, tenant_slug, tenant_is_active, invite_role) = if let Some(token) =
        req.invite_token
    {
        let invite = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT tenant_id, role FROM tenant_invites WHERE token = $1 AND accepted = false AND expires_at > NOW()"
        )
        .bind(token)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| AppError::NotFound("Invalid or expired invite token".into()))?;

        sqlx::query(
            "UPDATE tenant_invites SET accepted = true, accepted_at = NOW() WHERE token = $1",
        )
        .bind(token)
        .execute(&mut *conn)
        .await?;

        let (name, slug, is_active) = load_tenant(&mut *conn, invite.0).await?;
        (invite.0, name, slug, is_active, Some(invite.1))
    } else if let Some(existing) = req.into_tenant {
        // Adoption: the workspace already exists (minted by the tag path, which wrote a tenant +
        // its free-plan row + a contact and NO user), so this call adds the missing owner to it
        // rather than minting a second workspace for the same person. The plan row is re-seated
        // idempotently (`ON CONFLICT (tenant_id) DO NOTHING`).
        let (name, slug, is_active) = load_tenant(&mut *conn, existing).await?;
        seat_entry_plan(&mut *conn, existing, req.entry_plan_slug).await?;
        (existing, name, slug, is_active, None)
    } else {
        let (name, slug) = tenant_identity(&req, &owner_name)?;
        let tenant_id = Uuid::new_v4();
        let row: (String, String, Option<bool>) = sqlx::query_as(
            r#"INSERT INTO tenants (id, name, slug, probe_harness)
               VALUES ($1, $2, $3, $4)
               RETURNING name, slug, is_active"#,
        )
        .bind(tenant_id)
        .bind(&name)
        .bind(&slug)
        .bind(req.harness)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref dbe) = e {
                if dbe.constraint() == Some("tenants_slug_key") {
                    return AppError::Duplicate(format!("Tenant slug '{}' already exists", slug));
                }
            }
            AppError::Database(e)
        })?;
        // The mint and its plan row commit TOGETHER, so a workspace can never land row-less and
        // resolve through `module_registry::resolve`'s `no_plan` arm (every module granted, no
        // numeric ceiling).
        seat_entry_plan(&mut *conn, tenant_id, req.entry_plan_slug).await?;
        (tenant_id, row.0, row.1, row.2, None)
    };

    // ── 1b. the account's first workspace (kanban t_6099a407) ────────────────────
    // A brand-new account must ARRIVE in the documented state: one default workspace. Migration
    // 124 created the table and backfilled every tenant that existed then ("every existing account
    // gets its default workspace so nothing is blank"), but nothing kept the NEXT account from
    // starting blank — a fresh signup answered `GET /api/workspaces` with `{"count":0}` and the
    // console's Workspaces screen opened on "This account has no workspace row yet". The mint is
    // the ONE place both doors pass through, so the row is written HERE, inside the caller's
    // transaction: a refusal later rolls it back with the tenant, and a committed account always
    // owns its default workspace. Guarded on the tenant having none, so an invite join into a
    // tenant that already has workspaces (and an adoption of one that does) adds nothing.
    ensure_first_workspace(&mut *conn, tenant_id, &tenant_name).await?;

    // ── 1c. the default behavioural cadence (David, 2026-12-04) ────────────────────────────────
    // A brand-new workspace must ARRIVE with follow-up already running: a new lead, a nudge when
    // there is no reply in three days, a follow-up when an email is opened, and a 30-day win-back.
    // All four are rules on events CoreSwift already emits — no model call, no credit spent and
    // nothing for the customer to author. Written in the SAME transaction as the mint, so an
    // account can never land cadence-less, and `WHERE NOT EXISTS` per step means the invite and
    // adoption arms (which re-enter this function) add nothing twice.
    //
    // SAVEPOINT, because a failed INSERT aborts the whole transaction: the cadence is a product
    // default, never a condition of having an account, so the failure is contained, logged, and
    // the account still exists — the console's cadence screen seeds the steps again on demand.
    if sqlx::query("SAVEPOINT default_cadence")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::automation::defaults::seed_default_cadence(&mut *conn, tenant_id).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT default_cadence")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the default follow-up cadence could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT default_cadence")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT default_cadence")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1c2. the ready-made "Job done" automation, IN DRAFT (kanban t_7b2f3629) ────────────────
    // Review request after 1 day, one reminder after 4 days, referral request after 7 days — the
    // rule arrives with the workspace turned OFF, so nothing is sent until the operator switches it
    // on. Same savepoint rule: a draft is a product default, never a condition of having an account.
    if sqlx::query("SAVEPOINT job_done_draft")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::referrals::service::ensure_draft_automation_conn(&mut *conn, tenant_id).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT job_done_draft")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the ready-made Job done automation could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT job_done_draft")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT job_done_draft")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1d. the template library (David, 2026-12-08; kanban t_cf475ea4) ────────────────────────
    // A brand-new workspace ARRIVES with its plan's lifecycle sequences as DRAFTS: the 27-template
    // catalogue is seeded (editable name/category/steps, stable code) and every template the plan
    // includes is installed as a `draft` campaign — nothing armed, nothing sent. A savepoint, because
    // a library is a product default, never a condition of having an account: a failure is logged and
    // the account still exists (the Templates tab seeds the catalogue again on demand).
    if sqlx::query("SAVEPOINT template_library")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::templates::seed::seed_workspace(&mut *conn, tenant_id, None).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT template_library")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the template library could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT template_library")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT template_library")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1e. the ONE starter tag: `hot` (kanban t_6eb0d9fc, narrowed by t_e17a40cb) ──────────
    // David 2026-12-28: no tag vocabulary pre-populates — a brand-new account is minted with the
    // one tag it needs to function, `hot` (a contact not tagged hot counts as warm; the `warm` tag
    // is created the first time someone applies it). No click tags, no source tags, no lifecycle
    // tags, and NO worker sweep backfills them: every other tag is created when first used. A
    // savepoint like the template library: a default tag is a product default, never a condition
    // of having an account.
    if sqlx::query("SAVEPOINT temperature_tags")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::tags::temperature::seed_for_tenant_tx(&mut *conn, tenant_id).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT temperature_tags")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the starter `hot` tag could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT temperature_tags")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT temperature_tags")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1f. the per-tenant link-type catalogue (migration 332) ────────────────────────────────
    // The CATALOGUE only (settings rows: which link types exist). No tag rows are minted here
    // (t_e17a40cb): a link type's click tag is created the first time a tracked link of that type
    // is made. Same best-effort shape: a default catalogue is a product default, never a condition
    // of having an account (the worker's `tracked_links::system_tags::ensure_all` sweep fills any
    // workspace that missed it — catalogue rows only).
    if sqlx::query("SAVEPOINT link_categories")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::tracked_links::system_tags::seed_for_tenant_tx(&mut *conn, tenant_id).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT link_categories")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the link-type catalogue could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT link_categories")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT link_categories")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1g. the default lead-scoring criteria (migration 334) ──────────────────────────────────
    // Same best-effort shape: the scoring criteria are a product default, never a condition of
    // having an account — the worker's `scoring::seed::ensure_all` sweep fills any workspace that
    // missed it. Seeded ONCE; a workspace's own edits are never overwritten.
    if sqlx::query("SAVEPOINT scoring_rules")
        .execute(&mut *conn)
        .await
        .is_ok()
    {
        match crate::scoring::seed::seed_for_tenant_tx(&mut *conn, tenant_id).await {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT scoring_rules")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the default scoring criteria could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT scoring_rules")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT scoring_rules")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 1h. the product gallery examples (Card 13) ─────────────────────────────────────────────
    // A BRAND-NEW account opens the gallery and SEES what the features look like: four example
    // items (each labelled Example, internal, never counted in revenue, editable or removable in
    // one click) in the account's default group. Skipped for an invite join / adoption, and the
    // seeder itself refuses any account that already has its own products.
    let brand_new_account =
        req.invite_token.is_none() && req.into_tenant.is_none() && invite_role.is_none();
    if brand_new_account
        && sqlx::query("SAVEPOINT product_examples")
            .execute(&mut *conn)
            .await
            .is_ok()
    {
        match crate::products::catalog::seed_examples_tx(&mut *conn, tenant_id, &tenant_name).await
        {
            Ok(_) => {
                let _ = sqlx::query("RELEASE SAVEPOINT product_examples")
                    .execute(&mut *conn)
                    .await;
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, error = %e,
                    "the product gallery examples could not be seeded for a new account");
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT product_examples")
                    .execute(&mut *conn)
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT product_examples")
                    .execute(&mut *conn)
                    .await;
            }
        }
    }

    // ── 2. the other unique index on `users`: (tenant_id, email) ───────────────────────────────
    // This is the message that tells a team member they already belong to THIS workspace.
    let existing = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM users WHERE tenant_id = $1 AND lower(email) = lower($2)",
    )
    .bind(tenant_id)
    .bind(req.email)
    .fetch_one(&mut *conn)
    .await?;

    if existing > 0 {
        return Err(AppError::Duplicate(format!(
            "User with email '{}' already exists in this tenant",
            req.email
        )));
    }

    // ── 3. the seat ceiling (the `limits` module's `limit_max_users`) ──────────────────────────
    // The rejection happens inside the transaction, so a 402 rolls the workspace, the plan row and
    // a burnt invite back with it.
    let user_usage = crate::features::count_active_users(db, tenant_id).await;
    crate::features::enforce_usage_limit(
        db,
        tenant_id,
        "limit_max_users",
        "User",
        "users",
        user_usage,
    )
    .await?;

    // ── 4. the owner user ─────────────────────────────────────────────────────────────────────
    // ONE SIGN-UP PATTERN (David, 2026-12-14; fleet rule bus seq 5597): the account is created
    // with an UNKNOWABLE placeholder hash nobody is told. `users.password_set_at` stays NULL, so
    // `login` refuses the row ("has not chosen a password yet") until the single-use
    // "set your password" link is spent — the caller mails it through
    // `auth::account_claim::issue` right after the mint commits.
    let password_hash = super::handlers::hash_password(&super::account_claim::unknown_password())?;

    let is_first_user =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_one(&mut *conn)
            .await?
            == 0;

    // A first user owns the tenant. Everyone else gets the role the inviter chose.
    let role = if is_first_user {
        "owner"
    } else {
        invite_role.as_deref().unwrap_or("member")
    };

    let user = sqlx::query_as::<_, TeamMember>(
        r#"INSERT INTO users (id, tenant_id, email, password_hash, name, role)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(req.email)
    .bind(&password_hash)
    .bind(&owner_name)
    .bind(role)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| {
        // Two signups racing on the same address cannot both pass the pre-check: whichever loses
        // hit a unique index, and that violation has to read as the same 409 instead of a 500.
        // `idx_users_email_lower` is the case-insensitive backstop (migration 264); the two older
        // identities are matched too, so a restored dump that carries only those still refuses in
        // words rather than in a 500.
        if let sqlx::Error::Database(ref dbe) = e {
            if matches!(
                dbe.constraint(),
                Some("users_email_key")
                    | Some("idx_users_tenant_email")
                    | Some("idx_users_email_lower")
            ) {
                return super::handlers::email_taken_error(req.email);
            }
        }
        AppError::Database(e)
    })?;

    // ── 5. the account's API key — minted HERE, in the same transaction (kanban t_7863696b) ────
    // Two doors reach this function (the public signup and the machine provisioning endpoint), so
    // the mint lives at the ONE account writer: every account that exists has a key, and a refusal
    // after this point rolls the key back with the workspace and the user.
    // Labelled `MCP — <account>` (David 2026-11-25, plan §6 rule 5): the account's OWN name, in the
    // SAME transaction as the account row, so no account is ever keyless and a new account's key is
    // recognisable on the API Keys screen without the customer renaming it.
    //
    // `if_missing` (kanban t_a68c7658): the invite and adoption arms land on a workspace that may
    // already be keyed — by a signup, or by the tag sink that adopted it — and an unconditional mint
    // would leave that workspace with TWO secrets, one of them handed to a non-owner teammate.
    let api_key = crate::personal_api_keys::mint_account_key_if_missing(
        &mut *conn,
        tenant_id,
        Some(user.id),
        &tenant_name,
    )
    .await?;

    Ok(CreatedAccount {
        user,
        tenant_id,
        tenant_name,
        tenant_slug,
        tenant_is_active,
        is_first_user,
        api_key,
    })
}

/// The ONE predicate for "this app has a free plan with this slug". Shared by the seat below, the
/// account door's pre-check and the admin console's validation, so the three can never disagree
/// about what a free entry plan is.
pub(crate) const ENTRY_PLAN_SQL: &str =
    "SELECT id FROM plans WHERE slug = $1 AND is_active = true AND price_monthly = 0 LIMIT 1";

/// The plan a mint will be seated on, or `None` when this app has no such free, active plan (the
/// mint must then be refused with 422 rather than seated on something paid).
pub async fn entry_plan_id(db: &PgPool, entry_plan_slug: &str) -> Result<Option<Uuid>, AppError> {
    Ok(sqlx::query_scalar(ENTRY_PLAN_SQL)
        .bind(entry_plan_slug)
        .fetch_optional(db)
        .await?)
}

/// Seat the entry plan on a workspace, refusing anything that is not a free, active plan.
///
/// The predicate is the app's OWN (`plans.slug` + `is_active` + `price_monthly = 0`) — a sibling
/// app's plan name can never resolve here, and a paid tier cannot be seated by a setting. The
/// statement is the one the signup seat writes, and `tenant_plans_tenant_id_key` is a real UNIQUE
/// constraint, so `ON CONFLICT (tenant_id) DO NOTHING` never overwrites an existing row.
pub async fn seat_entry_plan(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    entry_plan_slug: &str,
) -> Result<(), AppError> {
    let plan_id: Option<Uuid> = sqlx::query_scalar(ENTRY_PLAN_SQL)
        .bind(entry_plan_slug)
        .fetch_optional(&mut *conn)
        .await?;

    let Some(plan_id) = plan_id else {
        return Err(AppError::Validation(format!(
            "No free plan '{entry_plan_slug}' is configured in this app: a plan with that slug, \
             is_active = true and price_monthly = 0 is required"
        )));
    };

    // The entry plan is free by definition (ENTRY_PLAN_SQL), and a free seat is perpetual — the
    // same convention `cancel_subscription` writes. The table's `now()/now()` defaults used to
    // leave a zero-length period behind, which the bill panel and the export read as "the period
    // this plan was paid for ended" on the day the workspace was created.
    //
    // The conflict arm repairs a DEGENERATE period on the same plan (ends <= starts) so a
    // re-seat fixes a row written by the old default; it never overwrites a live paid period and
    // never changes the plan (a workspace that since moved up keeps its plan).
    sqlx::query(
        r#"INSERT INTO tenant_plans
               (tenant_id, plan_id, status, billing_cycle,
                current_period_starts_at, current_period_ends_at)
           VALUES ($1, $2, 'active', 'monthly', NOW(), NOW() + INTERVAL '100 years')
           ON CONFLICT (tenant_id) DO UPDATE
               SET current_period_starts_at = EXCLUDED.current_period_starts_at,
                   current_period_ends_at = EXCLUDED.current_period_ends_at,
                   updated_at = NOW()
             WHERE tenant_plans.plan_id = EXCLUDED.plan_id
               AND tenant_plans.current_period_ends_at <= tenant_plans.current_period_starts_at"#,
    )
    .bind(tenant_id)
    .bind(plan_id)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

/// A caller-supplied workspace field that IS a customisation: NUL-free, trimmed, and `None` when
/// the caller sent nothing but whitespace.
///
/// The same optional-string shape the app already uses elsewhere
/// (`option.as_deref().map(str::trim).filter(|s| !s.is_empty())`), lifted out so both halves of
/// [`tenant_identity`] judge a value identically. The invisible NUL byte goes here for the same
/// measured reason the owner's name does: `tenants.name` / `tenants.slug` are text columns, so a
/// pasted control byte turned the whole signup into `500 Database error` with nothing created.
fn supplied(value: Option<&str>) -> Option<String> {
    value
        .map(crate::security::free_text::strip_nul)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The account's name and slug, exactly as the signup derives them — except that a supplied field
/// which is not a customisation falls back to the derived one (kanban t_2e40c9a5).
///
/// `owner_name` is the CALLER'S name already trimmed and NUL-stripped by `create_account`
/// (kanban t_0ab34bd3) — the auto arm is the owner's OWN NAME (David 2026-12-28, kanban
/// t_e17a40cb): a signup that supplies no account name is named after the person, NEVER
/// `"<First Last>'s Workspace"`.
///
/// `account_name`/`account_slug` are OPTIONAL and both used to be bound VERBATIM when supplied, so
/// `POST /api/auth/register` with `"account_name": "   "` stored `tenants.name = "   "` — a
/// workspace with a blank label in the tenant list. (`users.name` was never affected: the owner is
/// a real name. Cosmetic, but a label nobody can read.) Both halves are now trimmed, and a half
/// that trims away is not treated as "a workspace called nothing" but as NOT SUPPLIED: the name
/// falls back to the owner's own name, the slug to the address-derived one. One rule per column,
/// so a custom name is never thrown away because the slug was omitted (the old tuple match did
/// exactly that), and no caller that used to get a `201` now gets a refusal — a blank explicit
/// value is a caller saying "no preference", which is precisely what the auto arm is for.
fn tenant_identity(req: &MintRequest<'_>, owner_name: &str) -> Result<(String, String), AppError> {
    let name = supplied(req.account_name).unwrap_or_else(|| owner_name.trim().to_string());

    // The ADDRESS is the workspace's own host label (`<slug>.coreswiftcrm.com`), so it is checked
    // by the ONE predicate every door shares (`security::tenant_address`) instead of being bound
    // verbatim (2026-12-09). A CHOSEN address that is a platform host (`www`, `app`, `admin`,
    // `booking`, `inbox`) or that has nothing usable in it is refused with a sentence, because the
    // customer would otherwise be shown an address that is not theirs or does not resolve. A
    // derived one is normalised instead of refused: the caller never chose it, so a signup must
    // never be blocked on it.
    let slug = match supplied(req.account_slug) {
        Some(chosen) => {
            crate::security::tenant_address::checked(&chosen).map_err(AppError::Validation)?
        }
        None => {
            let local_part = req.email.split('@').next().unwrap_or("user");
            let base = format!("{}-{}", local_part, &Uuid::new_v4().to_string()[..8]);
            crate::security::tenant_address::normalise(&base)
                .unwrap_or_else(|| format!("account-{}", &Uuid::new_v4().to_string()[..8]))
        }
    };

    Ok((name, slug))
}

/// The name a minted account's first workspace carries: the account's own name, clipped to
/// `workspaces.name` (`VARCHAR(120)`). `tenants.name` allows 255, so an account named with more
/// than 120 characters would otherwise fail the INSERT (`22001`, a 500 on signup); every existing
/// writer normalises the label through this one function instead.
fn workspace_name(tenant_name: &str) -> String {
    let clipped: String = tenant_name.trim().chars().take(120).collect();
    let clipped = clipped.trim_end();
    if clipped.is_empty() {
        "Account".to_string()
    } else {
        clipped.to_string()
    }
}

/// Give a tenant its first, DEFAULT workspace — the documented shape of a fresh account.
///
/// `WHERE NOT EXISTS` makes the call idempotent and keeps the invite/adoption arms honest (a tenant
/// that already holds workspaces gets no second one, and its first is not re-flagged); the
/// `ON CONFLICT DO NOTHING` covers two mints racing for the same tenant, where
/// `ux_workspaces_one_default` (one default per tenant) would otherwise abort the loser.
async fn ensure_first_workspace(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    tenant_name: &str,
) -> Result<(), AppError> {
    let name = workspace_name(tenant_name);
    sqlx::query(
        r#"INSERT INTO workspaces (tenant_id, name, is_default)
           SELECT $1, $2, true
            WHERE NOT EXISTS (SELECT 1 FROM workspaces WHERE tenant_id = $1)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(tenant_id)
    .bind(&name)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Read a workspace's display fields by id.
async fn load_tenant(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<(String, String, Option<bool>), AppError> {
    sqlx::query_as::<_, (String, String, Option<bool>)>(
        "SELECT name, slug, is_active FROM tenants WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Account {} not found", id)))
}

#[cfg(test)]
mod tests {
    use super::{tenant_identity, validated_owner_name, MintRequest};
    use crate::errors::AppError;

    /// Every shape of "no name" a door can present — including the exact two the parent card
    /// measured live (`"   "` and `"\t\n "`) — is refused with the ONE shared message. This is
    /// door-independent by construction: both `/api/auth/register` and
    /// `/api/v1/internal/provision-free-account` refuse through this same function.
    #[test]
    fn a_whitespace_only_owner_name_is_refused_with_the_shared_message() {
        for blank in [
            "",
            " ",
            "   ",
            "\t",
            "\n",
            "\t\n ",
            "\u{a0}",
            " \u{2003} ",
            "\r\n",
        ] {
            match validated_owner_name(blank) {
                Err(AppError::Validation(message)) => {
                    assert_eq!(message, "name: is required", "input {blank:?}");
                }
                other => panic!("{blank:?} must be refused, got {other:?}"),
            }
        }
    }

    /// The same trim reaches the value, not just the gate: this is what `users.name` binds and what
    /// `tenant_identity` uses as the auto account name.
    #[test]
    fn a_padded_owner_name_is_trimmed_for_the_store_and_the_label() {
        assert_eq!(validated_owner_name("  Bob  ").unwrap(), "Bob");
        assert_eq!(validated_owner_name("\tBob\n").unwrap(), "Bob");
        assert_eq!(validated_owner_name("Bob").unwrap(), "Bob");
        assert_eq!(validated_owner_name("\u{a0}Bob\u{a0}").unwrap(), "Bob");
    }

    /// The invisible byte goes, every visible character stays (kanban measured live 2026-11-26:
    /// a pasted NUL in the name OR the workspace name answered `500 Database error` and created
    /// nothing). Both columns the mint writes are covered by the same rule.
    #[test]
    fn a_pasted_nul_is_stripped_and_the_visible_name_survives() {
        assert_eq!(validated_owner_name("Jo\u{0}hn").unwrap(), "John");
        match validated_owner_name("\u{0}\u{0}") {
            Err(AppError::Validation(message)) => assert_eq!(message, "name: is required"),
            other => panic!("a name of nothing but NULs must be refused, got {other:?}"),
        }
        let (name, slug) = identity(Some("Nul\u{0} Workspace"), Some("nul\u{0}-slug"));
        assert_eq!(name, "Nul Workspace");
        assert_eq!(slug, "nul-slug");
    }

    /// The same family, the OTHER input (kanban t_2e40c9a5): a whitespace-only `account_name` is
    /// not a customisation. The old bytes stored it verbatim, so the workspace label in the tenant
    /// list was blank. Every blank shape falls back to the derived label instead, and — because the
    /// halves are judged independently — the caller keeps the slug they did supply.
    #[test]
    fn a_whitespace_only_account_name_cannot_become_the_workspace_label() {
        for blank in ["", " ", "   ", "\t\n ", "\u{a0}", " \u{2003} "] {
            let (name, slug) = identity(Some(blank), Some("probe-x"));
            assert_eq!(
                name, "Bob",
                "a blank account_name ({blank:?}) must not be the stored label"
            );
            assert_eq!(name.trim(), name, "{blank:?} left padding on the label");
            assert!(!name.trim().is_empty(), "{blank:?} produced a blank label");
            assert_eq!(
                slug, "probe-x",
                "a blank name must not cost the caller their slug"
            );
        }
    }

    /// The control for the test above: a real pair IS the customisation, and it is trimmed on both
    /// halves exactly like `users.name`.
    #[test]
    fn a_supplied_pair_is_honoured_and_trimmed() {
        assert_eq!(
            identity(Some("  Acme Ltd  "), Some("  acme  ")),
            ("Acme Ltd".to_string(), "acme".to_string())
        );
    }

    /// One rule per column: the old tuple match fell to the auto arm and THREW AWAY a supplied
    /// custom name whenever the slug was omitted. The name now survives, and the slug is derived
    /// from the address.
    #[test]
    fn a_custom_name_survives_a_missing_slug() {
        let (name, slug) = identity(Some("Acme Ltd"), None);
        assert_eq!(name, "Acme Ltd");
        assert!(
            slug.starts_with("probe-x-"),
            "address-derived slug, got {slug:?}"
        );
        assert_eq!(slug.trim(), slug);
    }

    /// The untouched control: nothing supplied (and the same the other way round) derives both
    /// fields exactly as the signup always did.
    #[test]
    fn a_missing_pair_still_derives_both_fields() {
        let (name, slug) = identity(None, None);
        assert_eq!(name, "Bob");
        assert!(
            slug.starts_with("probe-x-"),
            "address-derived slug, got {slug:?}"
        );
        assert_eq!(slug.len(), "probe-x-".len() + 8);

        let (name, slug) = identity(None, Some("  acme "));
        assert_eq!(name, "Bob");
        assert_eq!(slug, "acme");
    }

    /// The first workspace is named from the account and never overflows the column: a mint whose
    /// account name is longer than `workspaces.name` allows must still CREATE the row (the defect
    /// this covers is an account with no workspace at all, not a truncated label).
    #[test]
    fn the_first_workspace_is_named_from_the_account_and_fits_the_column() {
        use super::workspace_name;

        assert_eq!(
            workspace_name("Bob's Workspace"),
            "Bob's Workspace",
            "an ordinary account name is the workspace name verbatim"
        );
        assert_eq!(
            workspace_name("  Acme Ltd  "),
            "Acme Ltd",
            "the label is trimmed, like every other stored label"
        );

        // `tenants.name` is VARCHAR(255); `workspaces.name` is VARCHAR(120).
        let long = "x".repeat(255);
        let clipped = workspace_name(&long);
        assert_eq!(clipped.chars().count(), 120);
        assert_eq!(clipped, "x".repeat(120));

        // Counted in CHARACTERS, not bytes: a 120-char accented name fits the column.
        let accented = "\u{e9}".repeat(200);
        assert_eq!(workspace_name(&accented).chars().count(), 120);

        // A blank label can never be stored (the column is NOT NULL and a blank workspace name is
        // what the console's own validator refuses).
        assert_eq!(workspace_name("   "), "Account");
    }

    /// One mint request, with only the two optional account fields varying.
    fn identity(account_name: Option<&str>, account_slug: Option<&str>) -> (String, String) {
        identity_result(account_name, account_slug).expect("an ordinary identity always mints")
    }

    /// The same, WITHOUT unwrapping — the arm that proves a refused ADDRESS never mints.
    fn identity_result(
        account_name: Option<&str>,
        account_slug: Option<&str>,
    ) -> Result<(String, String), AppError> {
        tenant_identity(
            &MintRequest {
                email: "probe-x@example.invalid",
                name: "Bob",
                account_name,
                account_slug,
                invite_token: None,
                into_tenant: None,
                entry_plan_slug: "free",
                harness: None,
            },
            "Bob",
        )
    }

    /// The address is the workspace's HOST LABEL, so it is checked before the INSERT (2026-12-09):
    /// a platform host or a value with nothing usable is refused with a sentence, and a messy value
    /// is normalised into a label the edge can route (measured live before this: `Acme_Plumbing`
    /// was stored verbatim and `Acme_Plumbing.coreswiftcrm.com` did not resolve).
    #[test]
    fn the_workspace_address_is_checked_before_it_is_minted() {
        for reserved in ["www", "APP", "admin", "booking", "inbox"] {
            let err = identity_result(Some("Acme"), Some(reserved)).expect_err("must be refused");
            assert!(
                err.to_string().contains("CoreSwift address"),
                "{reserved}: {err}"
            );
        }
        let (_, slug) = identity(Some("Acme Plumbing"), Some("Acme_Plumbing"));
        assert_eq!(slug, "acme-plumbing");
        // A blank explicit slug is "no preference" and falls back to the derived address, which is
        // normalised too — never an empty host label.
        let (_, derived) = identity(None, Some("   "));
        assert!(derived.starts_with("probe-x-"), "{derived}");
    }
}
