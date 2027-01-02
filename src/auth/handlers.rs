//! Auth handlers: register, login, refresh, me, logout.
//!
//! All handlers are tenant-scoped. On register, a new tenant can be created
//! or an existing tenant slug can be specified.

use axum::{
    extract::{Extension, Request, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use chrono::Utc;
use serde_json::{json, Value};
use uuid::Uuid;

use argon2::{Argon2, PasswordHasher};
use password_hash::SaltString;

use super::attempt_guard;
use super::middleware;
use super::models::*;
use crate::errors::{ApiResult, AppError};
use crate::security::email_addr;
use crate::sql_json::row_json;
use crate::AppState;

/// Request header a fleet harness sets to record that the tenant it is about to mint is a probe.
/// Its value lands verbatim in `tenants.probe_harness` (migration 099). Fleet policy:
/// `/opt/swift/docs/fleet-probe-residue-policy-2026-09-28.md` (answers 3(b)/3(c), card t_66db3251).
pub(crate) const HARNESS_HEADER: &str = "x-swift-harness";

/// Validate a harness marker: `trim()`, lowercase, then `^[a-z0-9][a-z0-9._-]{2,63}$`.
///
/// A missing header, a non-UTF-8 value, or a value that fails the shape all yield `None`, and the
/// tenant is created with `probe_harness = NULL` — a rejected value must never fail the signup, so
/// there is no error path here at all.
///
/// The marker is read from this HEADER only, never from a body or query field: the signup body is
/// attacker-controlled on a public route, and the header is the convention the fleet's harnesses
/// follow. Validated by hand rather than by `regex` — the crate is not in the dependency graph, and
/// the check is a byte scan. `to_lowercase()` can lengthen a non-ASCII string, but every byte it
/// could produce (`0xC3`… `0xFF`) fails the class test below, so a non-ASCII value is always `None`.
pub(crate) fn harness_marker(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(HARNESS_HEADER)?.to_str().ok()?;
    let value = raw.trim().to_lowercase();
    let bytes = value.as_bytes();
    if bytes.len() < 3 || bytes.len() > 64 {
        return None;
    }
    let shaped = bytes.iter().enumerate().all(|(i, b)| match b {
        b'a'..=b'z' | b'0'..=b'9' => true,
        // `[a-z0-9._-]{2,63}` — the first character can never be one of these.
        b'.' | b'_' | b'-' => i > 0,
        _ => false,
    });
    shaped.then_some(value)
}

/// POST /api/auth/register — Create a new account.
/// Every signup creates their own isolated tenant (account).
/// Admins and tenants are both full account holders — no distinction.
/// Provide account_name/slug to customize, or one is auto-generated from email.
/// Provide invite_token to join an existing tenant as a team member.
/// Everything one self-serve signup produced, for the doors that share the path.
pub(crate) struct SelfServeSignup {
    pub account: crate::auth::signup::CreatedAccount,
    pub email: String,
    pub name: String,
    pub industry_pack_code: Option<String>,
}

/// The ONE self-serve signup path: the gates, the account mint, the starter Deals board and the
/// single-use credentials link (kanban t_dc73741d). Called by the console door
/// (`POST /api/auth/register`) and by the public booking page's "create a free CoreSwift account"
/// (`POST /api/public/booking/account/signup`). Sharing it means the operator's signup switch, the
/// named-workspace requirement, one-email-one-account, "sign-up never takes a password" and the
/// credentials mail can never be enforced on one door and forgotten on the other.
pub(crate) async fn self_serve_signup(
    state: &AppState,
    headers: &HeaderMap,
    mut req: RegisterRequest,
) -> Result<SelfServeSignup, AppError> {
    // ── Address boundary (kanban t_9252c512) ────────────────────────────────────────────────
    // FIRST, before any SELECT and long before any INSERT. `users.email` is both the login identity
    // and the only address the welcome/credentials mail can ever reach; this handler used to check
    // only `contains('@')` and bind `req.email` verbatim, so `a@b`, `bad@`, `@x.com` and `" a@b "`
    // all became real accounts no mail could ever be delivered to. normalize() trims + lowercases
    // as well as validates, and the normalised value is what the dup check reads, the INSERT
    // stores, the tokens carry and the welcome mail is sent to.
    req.email = email_addr::normalize(&req.email).map_err(AppError::Validation)?;

    // ── Name boundary (kanban t_0ab34bd3) ───────────────────────────────────────────────────
    // `req.name` feeds THREE things on this door: the seat-ceiling/duplicate work below, the
    // `users.name` bind and the workspace label (both inside `signup::create_account`), and the
    // credentials mail sent at the bottom of this function. The old test here was
    // `req.name.is_empty()`, which a whitespace-only name passes, so `"   "` was stored verbatim
    // as `users.name` and minted the workspace `"   's Workspace"`. The REFUSAL now lives at the
    // ONE writer (`signup::create_account`), which the machine door
    // (POST /api/v1/internal/provision-free-account) also calls; trimming here as well means this
    // door's own mail and its copy of the value carry the SAME trimmed bytes the writer stores,
    // and the message is the writer's own so the two doors can never disagree about one input.
    req.name = req.name.trim().to_string();
    if req.name.is_empty() {
        return Err(AppError::Validation("name: is required".to_string()));
    }

    // ── The workspace must be NAMED by the person signing up (David, 2026-11-14) ──────────────
    // Every account is created with exactly one workspace, and that workspace's name becomes the
    // address its team and customers use (`<slug>.coreswiftcrm.com`, `/b/<calendar>`, the mail
    // screens). Auto-naming it "<name>'s Workspace" left every account carrying a placeholder
    // nobody chose, which then spread across the system. So the self-serve door REQUIRES it.
    //
    // Deliberately enforced HERE and not in the writer: the machine door
    // (POST /api/v1/internal/provision-free-account) builds the same request with no name and
    // must keep minting; this gate applies to a human signing up, including someone accepting an
    // invite (who is joining a named workspace and is not asked for one).
    let joining_existing = req
        .invite_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| !t.is_empty());

    // ── THE OPERATOR'S SIGNUP SWITCH, HONOURED (2026-11-30) ─────────────────────────────────
    // The Site Configuration panel has drawn "Enable Signups — Allow new users to register"
    // since the console existed and saved it to `admin_settings.coreswift_site`, but nothing
    // read the key: an operator who unticked it still had every self-serve signup minted, and
    // live carried `false` on a door that was wide open. Read the SAME merged settings the
    // panel serves, so the switch and the door can never disagree again.
    //
    // ONLY the fresh self-serve arm is gated. `joining_existing` (accepting an invite) is a
    // person joining a workspace that already exists and was named for them; the machine door
    // (`POST /api/v1/internal/provision-free-account`) calls `signup::create_account` directly
    // and never reaches this handler — a tag-provisioned account is not a public signup.
    if !joining_existing {
        let settings = crate::admin_actions::site_handler::load_settings(&state.db).await?;
        let open = settings
            .get("enable_signups")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !open {
            return Err(AppError::ForbiddenReason(
                "New signups are closed right now: this workspace's operator has turned them off. \
                 If you were invited, open the invite link from your email to join."
                    .to_string(),
            ));
        }
    }

    if !joining_existing
        && req
            .account_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .is_none()
    {
        return Err(AppError::Validation(
            // Name the field THIS door reads. It used to say `workspace_name`, which no request
            // struct in the app declares: a caller who followed the refusal sent
            // {"workspace_name":"X"} and was refused again, forever (kanban t_2af2ee28). The
            // console/mobile happen to know it is `account_name`; a third-party caller reads the
            // message, so the message must carry the truth. `workspace_name` remains the name of
            // the derived value inside auth::signup — that is internal and unchanged.
            "account_name: is required — name your account (for example your company name); it becomes the address your team and customers use".to_string(),
        ));
    }

    // ── Sign-up never takes a password (David, 2026-12-14; fleet rule bus seq 5597) ────────────
    // ONE SIGN-UP PATTERN FOR EVERY PUBLIC APP: sign-up collects name, email and workspace only —
    // no password field, no auto-login. The server creates the account with an unknowable
    // placeholder hash and emails a single-use "set your password" link (account_claim::issue
    // below). A caller that still supplies a password is refused in words rather than honoured.
    if !req.password.trim().is_empty() {
        return Err(AppError::BadRequest(
            "Sign-up does not take a password. Send your name, email and workspace only — we \
             create the account and email you a single-use link to choose your password."
                .to_string(),
        ));
    }

    // "What kind of business is this?" (kanban t_57952d51): checked BEFORE any row is written, so an
    // unknown business type is a sentence the visitor can fix rather than an account that quietly
    // loaded nothing.
    let industry_pack_code = req
        .industry_pack
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("none"))
        .map(|c| c.to_ascii_lowercase());
    if let Some(code) = industry_pack_code.as_deref() {
        if crate::industry_packs::packs::get(code).is_none() {
            return Err(AppError::BadRequest(
                "That business type is not one we set up yet — leave it blank or pick one from the \
                 list."
                    .to_string(),
            ));
        }
    }

    // `users.email` carries a GLOBAL unique constraint (`users_email_key`, migration 002) and
    // `login` resolves a user by email alone — one address, one workspace, forever. Since 2026-12-06
    // (kanban t_3fc9a11a) the identity is the LOWER-CASE address (`idx_users_email_lower`, migration
    // 264), so this pre-check compares `lower(email)`: without it, `MReed@x.com` slipped past the
    // check, minted a workspace, and only then hit the index as a 500 "Database error" — the exact
    // retry-then-two-accounts path this card closes.
    if sqlx::query_scalar::<_, String>(
        "SELECT email FROM users WHERE lower(email) = lower($1) LIMIT 1",
    )
    .bind(&req.email)
    .fetch_optional(&state.db)
    .await?
    .is_some()
    {
        return Err(email_taken_error(&req.email));
    }

    // Everything that creates rows — the workspace, the entry-plan row, the accepted invite and
    // the owner user — is ONE unit minted by ONE writer (`auth::signup::create_account`, kanban
    // t_e968e9ad). The machine door `POST /api/v1/internal/provision-free-account` calls the same
    // function, so the two doors can never drift into two account shapes. It runs on a
    // transaction, so a rejection at any point (the duplicate check, the seat ceiling, a missing
    // free plan) leaves no orphan tenant and no burned invite.
    let mut tx = state.db.begin().await.map_err(AppError::Database)?;

    // The harness marker is read from the header ONCE, before the tenant exists, and only ever
    // reaches the INSERT arm that mints a tenant; the invite arm joins an existing tenant and has
    // nothing to mark.
    let harness = harness_marker(&headers);
    let account = crate::auth::signup::create_account(
        &state.db,
        &mut tx,
        crate::auth::signup::MintRequest {
            email: &req.email,
            name: &req.name,
            account_name: req.account_name.as_deref(),
            account_slug: req.account_slug.as_deref(),
            invite_token: req.invite_token.as_deref(),
            into_tenant: None,
            // The self-serve signup keeps the platform default; the tag door is the one with the
            // operator-configurable entry plan (`provision_entry_plan_slug`).
            entry_plan_slug: crate::billing::DEFAULT_PLAN_SLUG,
            harness: harness.as_deref(),
        },
    )
    .await?;

    let tenant_id = account.tenant_id;

    // The workspace, its entry plan and the owner user are one unit: nothing above this line
    // survives a failure here.
    tx.commit().await.map_err(AppError::Database)?;

    // The workspace opens on a usable Deals board. `deals::writer::ensure_pipeline` is the SAME
    // funnel the API-push and first-deal paths use: it creates the starter pipeline (and its six
    // canonical stages) only when the workspace has none, and leaves a shaped one alone. Best
    // effort by design — the account is already committed above, so a failure here is logged and
    // the signup still answers (an empty board is a worse first run, never a failed signup).
    if let Err(e) = crate::deals::writer::ensure_pipeline(state, tenant_id, None, None).await {
        tracing::warn!(error = %e, tenant = %tenant_id, "self_serve_signup: could not seed the starter pipeline");
    }

    // The single-use "set your password" link is mailed by the door that called us, through
    // `issue_credentials_mail`: the console door loads the trade's industry pack FIRST and mails
    // after (so a customer who clicks at once lands in a workspace that already has its kit — the
    // original order), and the booking-page door has no pack to load and mails straight away.
    Ok(SelfServeSignup {
        email: req.email,
        name: req.name,
        account,
        industry_pack_code,
    })
}

/// Email the single-use "set your password" link for a freshly created account and latch the
/// undelivered state the roster reads. Returns whether the mail actually left.
pub(crate) async fn issue_credentials_mail(
    state: &AppState,
    tenant_id: Uuid,
    user_id: Uuid,
    email: &str,
    name: &str,
) -> bool {
    // The ONE-MAIL-OUTSIDE: the single-use "set your password" link (account_claim::issue). AWAITED
    // and its outcome reported: false means the account exists with no usable password AND no
    // delivered link — the page says so and points at "Forgot password?".
    let credentials_emailed =
        crate::auth::account_claim::issue(&state.db, tenant_id, user_id, email, name).await;

    // Latch the state the roster reads: the link mail did not go out, so this person has no way in
    // until someone sends a new link. The account is already minted; refusing the signup here
    // would be worse than the state it describes.
    if !credentials_emailed {
        if let Err(e) = sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
            .bind(user_id)
            .execute(&state.db)
            .await
        {
            tracing::warn!(
                error = %e,
                user = %user_id,
                "self_serve_signup: could not mark the undelivered password link"
            );
        }
    }
    credentials_emailed
}

/// POST /api/auth/register — Create a new account (name, email and workspace; the server emails a
/// single-use link to set the password — no password is taken and no session is handed back).
pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<impl IntoResponse> {
    // Carried beside the shared path's call: the tier the visitor picked on the price list (see the
    // plan-request block below) and the interval they picked with it.
    let plan_slug = req.plan_slug.clone();
    let billing_cycle = req.billing_cycle.clone();
    let SelfServeSignup {
        account,
        email,
        name,
        industry_pack_code,
    } = self_serve_signup(&state, &headers, req).await?;

    let user = account.user;
    let tenant_id = account.tenant_id;
    let tenant_name = account.tenant_name;
    let tenant_slug = account.tenant_slug;
    let tenant_is_active = account.tenant_is_active;
    let is_first_user = account.is_first_user;
    // Minted inside the signup transaction; the page shows it once here AND it stays viewable in
    // Settings (kanban t_7863696b).
    // `null` when this call joined a workspace that already held its key (an invite): the new
    // member is never handed the workspace's existing secret, and the owner sees it in Settings.
    let api_key = match account.api_key {
        Some(k) => json!({
            "id": k.id.to_string(),
            "name": k.name,
            "prefix": k.prefix,
            "key": k.key,
            "note": "Your account's API key. View and copy it any time in Settings > Integration Center."
        }),
        None => serde_json::Value::Null,
    };

    // Platform authority is resolved from the DATABASE by the token subject, never from
    // `user.role`: a fresh signup is `owner` of its own tenant, which grants nothing
    // platform-wide. The app shell gates its ADMIN nav on this value, so it ships in the payload.
    let platform_admin =
        crate::auth::platform_admin::is_platform_admin(&state.db, &user.id.to_string()).await?;

    // ── The business type picked at signup (kanban t_57952d51) ─────────────────────────────────
    // "What kind of business is this?" loads that trade's pack (ONE pipeline, tags, a service list
    // without prices, DRAFT emails and DRAFT automations) BEFORE the response returns, so a new
    // Courier account has its kit within the minute. Nothing is sent: every automation is saved
    // inactive and every email is a draft campaign. Best effort, like the starter pipeline below:
    // the account is already committed, so a pack failure is logged and reported in the response,
    // never turned into a failed signup.
    let industry_pack = match industry_pack_code.as_deref() {
        Some(code) => {
            match crate::industry_packs::service::load(
                &state.db,
                tenant_id,
                code,
                Some(user.id),
                "signup",
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        tenant = %tenant_id,
                        pack = code,
                        "register: account created but its industry pack could not be loaded"
                    );
                    json!({
                        "loaded": false,
                        "already_loaded": false,
                        "pack_code": code,
                        "error": format!("The industry pack could not be loaded just now: {e}"),
                    })
                }
            }
        }
        None => serde_json::Value::Null,
    };

    // The single-use "set your password" link goes out after the industry pack has loaded, in the
    // order this door has always used.
    let credentials_emailed =
        issue_credentials_mail(&state, tenant_id, user.id, &email, &name).await;

    // NO AUTO-LOGIN (David, 2026-12-14; bus seq 5597): the account has no password anyone knows,
    // so there is no session to hand back. The customer gets in only by spending the single-use
    // link below. The response keeps the token fields for older callers, always empty.
    let (access_token, refresh_token, expires_in) = (String::new(), String::new(), 0i64);
    // ── The tier the visitor picked on the price list (kanban t_71a3a39f) ───────────────────────
    // The price page's "Get started" buttons carry the tier as ?plan=<slug> through every sign-up
    // door (nginx map), the signup pane reads it and posts it HERE, and until this block existed the
    // slug died at the door: the buyer got a Free workspace and no operator ever learned they had
    // chosen Professional. Filed in the SAME request that mints the account — never a second call the
    // page has to make with the token — so an ad blocker, a dropped mobile connection or a closed tab
    // cannot lose the pick. The row carries the workspace this request just minted and the same
    // `source = 'plan_request'` + `plan_slug` pair the signed-in door writes, so it lands in ONE
    // operator queue, shows on the customer's own Billing screen, and its "Seat this plan" press
    // works without minting a second workspace (2026-12-03). Idempotent on (workspace, tier, still
    // open).
    //
    // Best effort by design: the account, its credentials mail and its API key are already real, so a
    // failure here is logged and the signup still answers 201 with `plan_request: null` — the page
    // then says nothing about the plan rather than promising a request nobody filed.
    let plan_request = match plan_slug.as_deref() {
        Some(slug) => crate::tickets::handlers::file_signup_plan_request(
            &state.db,
            tenant_id,
            &email,
            &name,
            slug,
            billing_cycle.as_deref(),
        )
        .await
        .unwrap_or_else(|e| {
            tracing::error!(
                error = %e,
                address = %email,
                "register: account created but its plan request could not be filed"
            );
            None
        })
        .unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    };

    let mut next_steps = vec![
        "Connect your apps — POST /api/native/apps/{slug}/connect".to_string(),
        "Create contacts — POST /api/contacts".to_string(),
        "Set up pipelines — POST /api/pipelines".to_string(),
    ];
    if is_first_user {
        next_steps.insert(
            0,
            format!(
                "Invite team members — use your tenant slug: '{}'",
                tenant_slug
            ),
        );
    }

    Ok((
        StatusCode::CREATED,
        Json(json!(RegisterResponse {
            access_token,
            refresh_token,
            token_type: "None".to_string(),
            expires_in,
            team_member: team_member_payload(
                user,
                platform_admin,
                Some(tenant_name.as_str()),
                false
            ),
            platform_admin,
            // Truthful answer to "did the set-password link mail leave?"
            credentials_emailed,
            api_key,
            plan_request,
            industry_pack,
            account: AccountResponse {
                id: tenant_id,
                name: tenant_name,
                slug: tenant_slug,
                is_active: tenant_is_active,
            },
            next_steps,
        })),
    ))
}

/// POST /api/auth/login — Authenticate and get tokens.
///
/// THE ATTEMPT GUARD (`auth::attempt_guard`, kanban t_7be42aa6) is checked FIRST, before the account
/// is even looked up, so the answer for a locked address is byte-identical whether or not that
/// address exists. It counts FAILED attempts only (a success clears the account key), and a request
/// it refuses is never counted — a locked-out caller cannot extend its own lock.
/// The credential check every password sign-in door shares (kanban t_dc73741d): the console
/// sign-in (`POST /api/auth/login`) and the public booking page's "sign in with your CoreSwift
/// account" (`POST /api/public/booking/account/signin`). It owns the attempt guard, the
/// password-set gate, the closed-account refusal, `last_login_at` and clearing the failure counter,
/// so a second door can never be a quieter place to guess a password.
pub(crate) async fn verify_signin(
    state: &AppState,
    headers: &HeaderMap,
    email: &str,
    password: &str,
) -> Result<TeamMember, AppError> {
    let guard = attempt_guard::Guard::new(
        attempt_guard::SCOPE_LOGIN,
        Some(email),
        crate::rate_limiter::client_ip_from_headers(headers),
    );

    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_signin_refused_locked",
            key_kind = %lock.key_kind,
            account = %attempt_guard::mask_email(email),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "sign-in refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyAttempts {
            retry_after_seconds: lock.seconds,
        });
    }

    // The same normalisation `register` stores by, matched case-insensitively so an account stored
    // with capitals (or created before normalisation existed — live has
    // `Swiftimpactsolutions@gmail.com`) still resolves when the customer retypes their address in
    // different casing. A malformed value is NOT refused here: login answers its own 401 for every
    // wrong credential, so it must not become an account-existence oracle — it simply matches
    // nothing.
    //
    // An unknown address is NOT an early return any more: it falls through to the same 401 arm as a
    // wrong password, because that arm is where the attempt is counted.
    let user = sqlx::query_as::<_, TeamMember>(
        "SELECT * FROM users WHERE lower(email) = $1 AND is_active = true",
    )
    .bind(email_addr::lookup_key(email))
    .fetch_optional(&state.db)
    .await?;

    // ── AN ACCOUNT THAT NEVER CHOSE A PASSWORD IS NEVER A USABLE LOGIN (David, 2026-12-14) ────
    // A signup, invite or admin-added account carries ONLY an unknowable placeholder hash; the way
    // in is the single-use "set your password" link, and spending it stamps `password_set_at`.
    // Refused BEFORE the hash check, because a "wrong password" answer would leave the customer
    // with no idea the mail is the door. An address with no row still gets the generic 401 below,
    // so this never becomes an existence oracle for strangers.
    if let Some(u) = user.as_ref() {
        let password_set: Option<chrono::DateTime<Utc>> =
            sqlx::query_scalar("SELECT password_set_at FROM users WHERE id = $1")
                .bind(u.id)
                .fetch_optional(&state.db)
                .await?
                .flatten();
        if password_set.is_none() {
            tracing::info!(
                user_id = %u.id,
                "sign-in refused: the account has not used its single-use set-password link yet"
            );
            return Err(AppError::ForbiddenReason(ACCOUNT_NO_PASSWORD_YET.into()));
        }
    }

    let user = match user {
        Some(user) => {
            if verify_password(password, &user.password_hash)? {
                user
            } else {
                // One failure, counted against the ACCOUNT and the ADDRESS. When it is the attempt
                // that trips the limit, one audit line per key is written before the 401 goes back.
                record_signin_failure(&state, &guard, Some((user.tenant_id, user.id)), email)
                    .await?;
                return Err(AppError::InvalidCredentials);
            }
        }
        None => {
            record_signin_failure(&state, &guard, None, email).await?;
            return Err(AppError::InvalidCredentials);
        }
    };

    // A CLOSED account (kanban t_ae02611a, migration 153). Checked here — after the password
    // verification above and after `user` is known — so this sentence can never become an
    // account-existence oracle: only a caller who proved the password is told the account is
    // closed. The row, the workspace and its figures are all kept for the operator; what is gone
    // is every way back in (`forgot_password` sends no link, `reset_password` and `refresh` refuse,
    // so nothing reopens it by accident).
    let closed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        return Err(AppError::ForbiddenReason(ACCOUNT_CLOSED_LOGIN.into()));
    }

    // Update last login
    sqlx::query("UPDATE users SET last_login_at = NOW() WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;

    // A SUCCESSFUL sign-in clears the account's failure counter (rule 5). The IP row is untouched —
    // otherwise one working credential would wipe the address's offence history for everyone behind
    // it. A closed account above never reaches here, so it never clears anything.
    guard.clear_account(&state.db).await?;

    Ok(user)
}

/// POST /api/auth/login — Authenticate and get tokens.
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> ApiResult<impl IntoResponse> {
    let user = verify_signin(&state, &headers, &req.email, &req.password).await?;

    let platform_admin =
        crate::auth::platform_admin::is_platform_admin(&state.db, &user.id.to_string()).await?;

    // `iat` may not predate the account's session line: signing in during the one-second window
    // after "sign out of all devices" must not hand back a token its own middleware refuses.
    let floor = session_floor(&state.db, user.id).await?;
    let (access_token, refresh_token, expires_in) = generate_tokens_at(&user, &state, floor)?;

    // The ACCOUNT's own name, so the console can say which account asked instead of "(unnamed)".
    let account_name = account_display_name(&state.db, user.tenant_id).await;
    let is_agency = tenant_is_agency(&state.db, user.tenant_id).await;

    Ok(Json(json!(TokenResponse {
        access_token,
        refresh_token,
        token_type: "Bearer".to_string(),
        expires_in,
        team_member: team_member_payload(user, platform_admin, account_name.as_deref(), is_agency),
        platform_admin,
    })))
}

/// POST /api/auth/refresh — Exchange refresh token for new access token.
pub async fn refresh(
    State(state): State<AppState>,
    Json(req): Json<RefreshRequest>,
) -> ApiResult<impl IntoResponse> {
    let claims = middleware::verify_token(&req.refresh_token, &state.config.jwt_secret)?;

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let user =
        sqlx::query_as::<_, TeamMember>("SELECT * FROM users WHERE id = $1 AND is_active = true")
            .bind(user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::Unauthorized)?;

    // A CLOSED account must not mint a fresh session from a refresh token it still holds (kanban
    // t_ae02611a). The session LINE alone cannot stop this: a refreshed token is minted NOW, i.e.
    // after the closure, so it would pass the boundary's "predates the line" test — the refusal has
    // to happen at the minting door itself. Same 401 a deleted/disabled row gets, because a closed
    // account holds no credential this app will honour.
    let closed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        return Err(AppError::Unauthorized);
    }

    let (access_token, _, expires_in) = generate_tokens(&user, &state)?;

    Ok(Json(json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": expires_in,
    })))
}

/// The ACCOUNT's display name (`tenants.name`) for a session — the label the operator's plan
/// queue and alert mail quote back ("Workspace: <name>"). Best-effort: a tenant row that has gone
/// (or a database hiccup) answers `None` and the payload simply omits the field, because a missing
/// label must never refuse a sign-in.
async fn account_display_name(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>("SELECT name FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

/// Whether this workspace runs the Agency tab (`tenants.is_agency`, kanban t_000d7e38). Best-effort
/// like [`account_display_name`]: a failed read answers `false` — the console then hides the nav
/// entry, and the server's own `require_agency` check is the boundary anyway.
async fn tenant_is_agency(db: &sqlx::PgPool, tenant_id: Uuid) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT is_agency FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// GET /api/auth/me — Get current user profile.
pub async fn me(State(state): State<AppState>, request: Request) -> ApiResult<impl IntoResponse> {
    let auth_header = request
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or(AppError::Unauthorized)?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or(AppError::Unauthorized)?;

    let claims = middleware::verify_token(token, &state.config.jwt_secret)?;

    // Parsed here rather than by `auth_middleware`, so the boundary's checks do not apply on
    // their own: apply BOTH here — the row must still exist and be enabled (kanban t_53fcb666)
    // and the session must not predate a password change (kanban t_80787a0f, measured live: this
    // handler answered 200 for a token the boundary had already refused on /api/tags).
    //
    // THE IDENTITY CHECK IS CROSS-TENANT BY NATURE, so an IMPERSONATION session (`role =
    // "impersonated"`, `sub` = the operator, `aid` = the customer) must run it in the SERVICE
    // scope — exactly as `auth_middleware` authenticates its bearer. Measured live 2026-12-09:
    // this handler answered 401 to a valid impersonation token because the operator's `users` row
    // is invisible inside the customer's row-level-security scope, and the console reads a 401
    // from HERE as a dead token (`reconcileSession` -> `logout(true)`), so "Switch business" and
    // "Open portfolio company" dropped the operator at the sign-in screen.
    let impersonation = claims.role == IMPERSONATION_ROLE;

    let (user, platform_admin) = if impersonation {
        crate::tenant_context::service(async {
            middleware::refuse_revoked_session(&state.db, &claims).await?;
            let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
            let user = sqlx::query_as::<_, TeamMember>(
                "SELECT * FROM users WHERE id = $1 AND is_active = true",
            )
            .bind(user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::Unauthorized)?;
            // The operator's own authority, from the DATABASE by token subject — never from the
            // `role` claim (which is `impersonated` here and ACCOUNT-scoped everywhere).
            let platform_admin =
                crate::auth::platform_admin::is_platform_admin(&state.db, &user.id.to_string())
                    .await?;
            Ok::<_, AppError>((user, platform_admin))
        })
        .await?
    } else {
        middleware::refuse_revoked_session(&state.db, &claims).await?;

        let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

        let user = sqlx::query_as::<_, TeamMember>(
            "SELECT * FROM users WHERE id = $1 AND is_active = true",
        )
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;

        // The same resolution /api/admin/* uses, so the shell and the router cannot disagree:
        // one source (`users.is_platform_admin`), one subject (the token), one request.
        let platform_admin =
            crate::auth::platform_admin::is_platform_admin(&state.db, &user.id.to_string()).await?;
        (user, platform_admin)
    };

    // WHICH WORKSPACE the console says it is inside. An impersonation session acts FOR the
    // customer (`claims.aid` — every scoped write already uses it), so the label and the
    // `account_id` the shell reads must name that workspace, not the operator's own.
    let account_tenant = if impersonation {
        Uuid::parse_str(&claims.aid).ok()
    } else {
        Some(user.tenant_id)
    };
    let account_name = match account_tenant {
        Some(tenant) => account_display_name(&state.db, tenant).await,
        None => None,
    };
    // The workspace's REAL plan name, on the identity read every console already makes. `plans` and
    // `tenant_plans` are read in the caller's own scope (the same scope `account_display_name` uses),
    // so a workspace can only ever learn its own tier.
    let plan_name = match account_tenant {
        Some(tenant) => crate::billing::handlers::tenant_plan_name(&state.db, tenant).await,
        None => None,
    };

    let is_agency = match account_tenant {
        Some(tenant) => tenant_is_agency(&state.db, tenant).await,
        None => false,
    };
    let mut payload = team_member_payload(user, platform_admin, account_name.as_deref(), is_agency);
    if impersonation {
        if let (Some(obj), Some(tenant)) = (payload.as_object_mut(), account_tenant) {
            obj.insert("account_id".to_string(), Value::String(tenant.to_string()));
        }
    }

    Ok(Json(json!({
        "team_member": payload,
        "platform_admin": platform_admin,
        "account_name": account_name,
        "plan_name": plan_name,
    })))
}

/// The `role` claim an operator's "view as customer" token carries (`POST /api/admin/impersonate`,
/// mintable only by a platform admin whose authority is resolved from the database by token
/// subject). One spelling, so the gates that accept it cannot drift apart.
pub(crate) const IMPERSONATION_ROLE: &str = "impersonated";

/// POST /api/auth/invite — Owner/admin creates an invite link for their tenant.
/// Auth middleware injects Claims as Extension.
pub async fn create_invite(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreateInviteRequest>,
) -> ApiResult<impl IntoResponse> {
    // The SAME workspace-admin test the rest of the platform uses (`owner`, `account_owner`,
    // `admin`, `agency_admin`). A literal pair here 403'd every real account owner and the
    // platform operator, which is how the Team screen and the workspace write were unreachable
    //.
    if !middleware::is_account_admin(&claims.role) {
        return Err(AppError::Forbidden);
    }

    // tenant_invites.role has a CHECK for admin/member only; validate here so a bad role is a
    // clean 422 instead of a constraint violation surfacing as a 500.
    let role = match req.role.trim() {
        "admin" => "admin",
        "member" => "member",
        _ => {
            return Err(AppError::Validation(
                "role must be 'admin' or 'member'".to_string(),
            ))
        }
    };

    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let token = uuid::Uuid::new_v4().to_string();

    sqlx::query(
        "INSERT INTO tenant_invites (id, tenant_id, token, role, expires_at) VALUES ($1, $2, $3, $4, NOW() + INTERVAL '7 days')"
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&token)
    .bind(role)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({
        "invite_token": token,
        "invite_url": format!("/auth/register?invite_token={}", token),
        "expires_in_days": 7,
        "role": role,
    })))
}

/// GET /api/auth/invites — List active invites for the tenant.
pub async fn list_invites(
    State(state): State<AppState>,
    request: Request,
) -> ApiResult<impl IntoResponse> {
    let claims = extract_claims(&request, &state)?;
    // This handler parses the bearer itself instead of running `auth_middleware`, so it does not
    // inherit the boundary's checks — apply them here: the user must still exist and be enabled
    // (kanban t_53fcb666) and the session must not predate a password change (t_80787a0f), or a
    // revoked token could still enumerate the workspace's open invites.
    //
    // In the SERVICE scope, because this is an identity check keyed on the token SUBJECT: an
    // impersonation session's subject is the operator, whose row is invisible inside the
    // impersonated workspace's scope (measured live 2026-12-09 — the Team screen answered 401
    // inside "view as customer"). The invite rows below still read the bearer's own workspace.
    crate::tenant_context::service(middleware::refuse_revoked_session(&state.db, &claims)).await?;
    // The SAME workspace-admin test the rest of the platform uses (`owner`, `account_owner`,
    // `admin`, `agency_admin`). A literal pair here 403'd every real account owner and the
    // platform operator, which is how the Team screen and the workspace write were unreachable
    //.
    if !middleware::is_account_admin(&claims.role) {
        return Err(AppError::Forbidden);
    }

    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let invites = sqlx::query_scalar::<_, serde_json::Value>(
        &row_json!("SELECT id, token, role, accepted, expires_at, created_at FROM tenant_invites WHERE tenant_id = $1 ORDER BY created_at DESC")
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({"invites": invites})))
}

/// POST /api/auth/logout — Invalidate tokens.
pub async fn logout(
    State(state): State<AppState>,
    request: Request,
) -> ApiResult<impl IntoResponse> {
    let auth_header = request
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or(AppError::Unauthorized)?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or(AppError::Unauthorized)?;

    let claims = middleware::verify_token(token, &state.config.jwt_secret)?;

    // Blacklist token in Redis for remaining expiry. An absent cache (the dbfree route proof)
    // behaves exactly like an unreachable one: the write is skipped and logout still answers.
    let now = Utc::now().timestamp() as usize;
    if claims.exp > now {
        let ttl = claims.exp - now;
        if let Some(mut conn) = state.redis.clone() {
            let _: Result<(), _> = redis::cmd("SET")
                .arg(&[format!("blacklist:{}", token)])
                .arg("1")
                .arg("EX")
                .arg(ttl)
                .query_async(&mut conn)
                .await;
        }
    }

    Ok(Json(json!({"message": "Logged out successfully"})))
}

/// POST /api/auth/logout-all — end EVERY session this account holds, on every device.
///
/// The fleet's session line (`users.sessions_valid_from`) is what `auth_middleware` and
/// `mid::refuse_revoked_session` judge every credential against, so moving it one second past now
/// retires every token minted before it — including the one this request arrived with, which is the
/// honest meaning of "sign out of all devices". A fresh sign-in afterwards mints a token whose `iat`
/// is newer than the line and works normally, so nothing is locked out: the password, the data and
/// the plan are untouched. The one-second step (not `NOW()`) is the same one `close_account` uses,
/// and for the same reason: `iat` has second granularity, so a token minted in the same second as
/// the line would otherwise survive; stepping past it is what makes "everywhere" true.
pub async fn logout_all(
    State(state): State<AppState>,
    request: Request,
) -> ApiResult<impl IntoResponse> {
    let token = request
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;

    let claims = middleware::verify_token(token, &state.config.jwt_secret)?;
    let user_id = uuid::Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let moved = sqlx::query(
        "UPDATE users \
            SET sessions_valid_from = date_trunc('second', NOW()) + interval '1 second' \
          WHERE id = $1",
    )
    .bind(user_id)
    .execute(&state.db)
    .await?;

    if moved.rows_affected() == 0 {
        return Err(AppError::Unauthorized);
    }

    tracing::info!(user = %user_id, "every session for this account was retired on request");
    Ok(Json(json!({ "status": "signed_out_everywhere" })))
}

// ========== Private helpers ==========

/// A returning user signing up again is the common case, not an exotic one — and it used to answer
/// a 500 "Database error". `users.email` is globally unique (`users_email_key`) and `login` resolves
/// a user by email alone, so an address belongs to exactly one workspace: say that, and say what to
/// do instead.
pub(crate) fn email_taken_error(email: &str) -> AppError {
    // ONE email = ONE account (David, 2026-12-06, kanban t_3fc9a11a): the sentence the person reads
    // is the same on every door, and it says what to DO. It is the FLEET sentence verbatim
    // (`signup::account_exists_refusal`), which the sibling apps answer word for word (kanban
    // t_18083483 rule 5: same refusal wording across apps) — the address is not interpolated, so
    // the bytes are identical everywhere.
    tracing::info!(email = %email, "signup refused: this address already holds an account");
    AppError::Duplicate(crate::auth::signup::account_exists_refusal())
}

/// Extract JWT claims from an Authorization header.
fn extract_claims(request: &Request, state: &AppState) -> Result<Claims, AppError> {
    let auth_header = request
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or(AppError::Unauthorized)?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or(AppError::Unauthorized)?;

    middleware::verify_token(token, &state.config.jwt_secret)
}

/// Count one failed sign-in against the ACCOUNT and the ADDRESS, and write the audit trail when the
/// attempt is the one that trips the limit.
async fn record_signin_failure(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    owner: Option<(Uuid, Uuid)>,
    typed_email: &str,
) -> ApiResult<()> {
    let locks = guard.record_attempt(&state.db).await?;
    for lock in &locks {
        audit_lock(
            state,
            guard,
            typed_email,
            owner,
            lock,
            "auth.login_locked",
            "failures",
        )
        .await;
    }
    Ok(())
}

/// One audit line per lock, in two places on purpose:
///   * a structured `WARN` in the app log, ALWAYS — that is the trail an operator reads without a
///     tenant in hand, and it is the floor the fleet standard asks for; and
///   * a row in `audit_logs` when the address belongs to an account, so the workspace's own Audit
///     screen shows the attempt against that workspace.
/// `audit_logs.tenant_id` is NOT NULL, so an unknown address cannot get the row — the WARN carries
/// the same fields, and neither the row nor the WARN ever holds the whole address.
async fn audit_lock(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    typed_email: &str,
    owner: Option<(Uuid, Uuid)>,
    lock: &attempt_guard::Lock,
    action: &str,
    count_field: &str,
) {
    let masked = attempt_guard::mask_email(typed_email);

    tracing::warn!(
        event = "auth_attempt_lock",
        action = action,
        scope = guard.scope_name(),
        key_kind = %lock.key_kind,
        account = %masked,
        ip = %guard.ip_text(),
        attempts = lock.attempts,
        lock_seconds = lock.seconds,
        "attempt guard locked a key"
    );

    let Some((tenant_id, user_id)) = owner else {
        return;
    };
    let mut changes = serde_json::json!({
        "scope": guard.scope_name(),
        "key_kind": lock.key_kind,
        "masked_email": masked,
        "attempts": lock.attempts,
        "lock_seconds": lock.seconds,
    });
    // The login scope's count is a FAILURE count; the reset scopes' is a request count. Same column,
    // named for what it means in that bucket so the trail cannot be misread later.
    if count_field == "failures" {
        changes["failures"] = serde_json::json!(lock.attempts);
    }

    crate::audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(user_id),
        action,
        "user",
        Some(user_id),
        Some(changes),
        Some(&guard.ip_text()),
    )
    .await;
}

/// One reset-door attempt: count it on the account and the address, then audit anything it locked.
async fn record_reset_failure(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    typed_email: &str,
    owner: Option<(Uuid, Uuid)>,
) -> ApiResult<()> {
    let locks = guard.record_attempt(&state.db).await?;
    for lock in &locks {
        audit_lock(
            state,
            guard,
            typed_email,
            owner,
            lock,
            "auth.reset_locked",
            "attempts",
        )
        .await;
    }
    Ok(())
}

/// Hash a password using argon2.
///
/// `pub(crate)` so `profile::handlers::change_password` hashes with the SAME parameters as
/// `register`/`login` — a second copy of this is how a hash scheme drifts and users get locked out.
pub(crate) fn hash_password(password: &str) -> Result<String, AppError> {
    use argon2::{
        password_hash::{PasswordHasher, SaltString},
        Argon2,
    };

    let salt = SaltString::generate(&mut rand::thread_rng());
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| AppError::Hash(format!("Failed to hash password: {}", e)))?;

    Ok(hash.to_string())
}

/// Verify a password against the stored argon2 hash.
pub(crate) fn verify_password(password: &str, hash: &str) -> Result<bool, AppError> {
    use argon2::{
        password_hash::{PasswordHash, PasswordVerifier},
        Argon2,
    };

    // A stored hash that is not a usable PHC string is NOT a credential: no password can ever
    // match it, so this is the ordinary "wrong password" answer at every call site (login answers
    // InvalidCredentials, change-password answers UnauthorizedReason). It must never become a 500 —
    // that both announces the row is broken and turns it into a probe target, which is exactly what
    // the two placeholder canaries in `users` were doing. Same rule FunnelSwift's sign-in states
    // (f2e6198) and WorkflowSwift's login already states.
    let Ok(parsed_hash) = PasswordHash::new(hash) else {
        return Ok(false);
    };

    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok())
}

/// The earliest instant a NEW session may claim it was minted: never earlier than the account's
/// session line (`GREATEST(password_changed_at, sessions_valid_from)`).
///
/// Why a door needs this: `POST /auth/logout-all` (and `close_account`) move the line one second
/// PAST now, because a token's `iat` has second granularity and a token minted in the same second
/// as the revocation would otherwise survive it. That +1s overshoot is what makes the revocation
/// complete — and it also means a sign-in landing INSIDE that one-second window would mint a token
/// the middleware immediately refuses (`iat < line`), i.e. the person signs out of every device and
/// the very next sign-in is rejected for a second. Clamping the new token's `iat` up to the line
/// closes that window without weakening the revocation: nothing minted BEFORE the line can ever be
/// clamped, so every session the person asked to end still ends.
async fn session_floor(db: &sqlx::PgPool, user_id: uuid::Uuid) -> Result<usize, AppError> {
    let line: Option<i64> = sqlx::query_scalar(
        "SELECT floor(EXTRACT(EPOCH FROM GREATEST(password_changed_at, sessions_valid_from)))::bigint \
           FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await?
    .flatten();
    Ok(line.unwrap_or(0).max(0) as usize)
}

/// Generate access and refresh tokens for a user.
fn generate_tokens(user: &TeamMember, state: &AppState) -> Result<(String, String, i64), AppError> {
    generate_tokens_at(user, state, 0)
}

/// [`generate_tokens`], with `iat` clamped up to `not_before` — see [`session_floor`].
fn generate_tokens_at(
    user: &TeamMember,
    state: &AppState,
    not_before: usize,
) -> Result<(String, String, i64), AppError> {
    let now = (Utc::now().timestamp() as usize).max(not_before);
    let access_exp = now + state.config.jwt_access_expiry as usize;
    let refresh_exp = now + state.config.jwt_refresh_expiry as usize;

    let access_claims = Claims {
        sub: user.id.to_string(),
        aid: user.tenant_id.to_string(),
        role: user.role.clone(),
        exp: access_exp,
        iat: now,
        aud: Some("coreswift-api".to_string()),
        iss: Some("coreswift".to_string()),
        wsid: None,
        scope: None,
    };
    let access_token = middleware::create_access_token(&access_claims, &state.config.jwt_secret)?;

    let refresh_claims = Claims {
        sub: user.id.to_string(),
        aid: user.tenant_id.to_string(),
        role: user.role.clone(),
        exp: refresh_exp,
        iat: now,
        aud: Some("coreswift-api".to_string()),
        iss: Some("coreswift".to_string()),
        wsid: None,
        scope: None,
    };
    let refresh_token = middleware::create_access_token(&refresh_claims, &state.config.jwt_secret)?;

    Ok((access_token, refresh_token, state.config.jwt_access_expiry))
}

/// POST /api/auth/forgot-password — Send password reset email
#[derive(serde::Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

pub async fn forgot_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ForgotPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── THE RESET BUCKET (attempt-guard rule 6, kanban t_7be42aa6) ──────────────────────────────
    // Checked and counted FIRST, in its OWN scope: hammering this route can never lock sign-in, and
    // hammering sign-in can never lock this. This door has no right/wrong answer — it always replies
    // "if that email is registered…" — so EVERY request counts here, not only failures.
    let guard = attempt_guard::Guard::new(
        attempt_guard::SCOPE_RESET_MAIL,
        Some(req.email.as_str()),
        crate::rate_limiter::client_ip_from_headers(&headers),
    );
    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            account = %attempt_guard::mask_email(&req.email),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "forgot-password refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }
    let reset_locks = guard.record_attempt(&state.db).await?;
    if !reset_locks.is_empty() {
        // The audit row needs a tenant, and the account is only known once the lookup below runs —
        // but this is the rare branch (once per lock), so it pays for its own lookup rather than
        // delaying the answer every other caller gets.
        let owner: Option<(Uuid, Uuid)> =
            sqlx::query_as("SELECT tenant_id, id FROM users WHERE lower(email) = $1")
                .bind(email_addr::lookup_key(&req.email))
                .fetch_optional(&state.db)
                .await?;
        for lock in &reset_locks {
            audit_lock(
                &state,
                &guard,
                &req.email,
                owner,
                lock,
                "auth.reset_locked",
                "attempts",
            )
            .await;
        }
    }

    // The SAME boundary rule as `register`, from the same function: an address that could never
    // receive the reset mail is refused with the same 422/field shape instead of silently
    // reporting "if the email exists…" for an address that cannot exist as a mailbox. The reply
    // stays unconditional for every well-formed address, so it still leaks nothing about accounts;
    // the lookup matches `lower(email)` so a row stored before normalisation still resolves.
    let email = email_addr::normalize(&req.email).map_err(AppError::Validation)?;

    // ── A PAUSED MAILER MUST NOT PROMISE A LINK (measured 2026-11-25) ───────────────────────────
    // This deployment's outbound mail is stopped by its own kill switch (`EMAIL_SENDING_PAUSED=1`,
    // the owner's 2026-11-20 bounce-rate stop). Until this branch existed the route queued nothing,
    // still answered "a reset link has been sent", and a locked-out customer waited for mail that
    // was never going to arrive — the same lie the signup door already refuses to tell (it reports
    // `credentials_emailed`). The stop is a DEPLOYMENT state, never a property of the address, so
    // this is answered BEFORE the account lookup and every caller gets the identical sentence: it
    // can never become an account-existence oracle. Lifting the stop restores the old answer with
    // no code change.
    if crate::communications::providers::mail_sending_paused() {
        return Ok(Json(json!({
            "message": "Email delivery is paused on this deployment right now, so a reset link \
                        cannot be sent to any address. Ask your workspace admin to set a new \
                        password for you from the console, then try this again once email has \
                        been restored.",
            "delivery": "paused"
        })));
    }

    // Look up user. `tenant_id` comes along because the mail path needs it: `outbound_messages.tenant_id`
    // is a NOT NULL FK to `tenants`, so queueing the reset with `Uuid::nil()` violated the constraint
    // and the send was swallowed by the `let _ =` below — the reset mail never left the box at all,
    // silently (measured 2026-10-08, kanban t_71cc3ad8). The row's own workspace is the correct tenant.
    let user = sqlx::query_as::<_, UserRow>(
        "SELECT id, name, tenant_id FROM users WHERE lower(email) = $1",
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await?;

    let user = match user {
        Some(u) => u,
        None => {
            // Don't reveal whether email exists — return success either way
            return Ok(Json(
                json!({"message": "If that email is registered, a reset link has been sent."}),
            ));
        }
    };

    // A CLOSED account must not receive a reset link (kanban t_ae02611a, migration 153): a reset
    // would mint a fresh credential on an account its owner closed, which is exactly the "reopen it
    // by accident" path the close handler exists to shut. The body is byte-identical to the one at
    // the end of this function, so this adds no account-existence signal — the mail just is not sent
    // and no token row is written.
    let closed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        return Ok(Json(
            json!({"message": "If that email is registered, a reset link has been sent."}),
        ));
    }

    // Create reset token (expires in 1 hour)
    let token = Uuid::new_v4().to_string();
    let expires_at = Utc::now() + chrono::Duration::hours(1);

    sqlx::query(
        "INSERT INTO password_resets (id, user_id, token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(user.id)
    .bind(&token)
    .bind(expires_at)
    .execute(&state.db)
    .await?;

    // Send reset email via template system
    let vars = json!({
        "name": user.name,
        "token": token,
        "app_url": "https://app.coreswiftcrm.com",
    });

    let _ = crate::email::send_template_email(
        &state.db,
        user.tenant_id,
        &email,
        "password_reset",
        &vars,
    )
    .await
    .map_err(|e| {
        tracing::warn!(error = %e, "Failed to send password reset email via template");
        e
    })
    .ok();

    Ok(Json(
        json!({"message": "If that email is registered, a reset link has been sent."}),
    ))
}

/// POST /api/auth/reset-password — Reset password using token
#[derive(serde::Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
}

pub async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ResetPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── THE RESET-TOKEN BUCKET (attempt-guard rule 6, kanban t_7be42aa6) ───────────────────────
    // Its OWN scope, so a locked sign-in cannot stop a customer from setting a new password (that is
    // the remedy the refusal sentence points them at). Two keys: the address (known only once the
    // token resolves) and, always, the caller's IP — guessing tokens from one address is bounded
    // even when no token ever matches.
    let ip = crate::rate_limiter::client_ip_from_headers(&headers);
    let ip_guard = attempt_guard::Guard::new(attempt_guard::SCOPE_RESET_TOKEN, None, ip);
    if let Some(lock) = ip_guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            ip = %ip_guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "reset-password refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }

    if req.password.len() < 8 {
        ip_guard.record_attempt(&state.db).await?;
        return Err(AppError::Validation(
            "Password must be at least 8 characters".to_string(),
        ));
    }

    // Find valid reset token
    let reset = sqlx::query_as::<_, PasswordResetRow>(
        "SELECT id, user_id, expires_at, used FROM password_resets WHERE token = $1",
    )
    .bind(&req.token)
    .fetch_optional(&state.db)
    .await?;

    let Some(reset) = reset else {
        // A token that matches nothing is the guess this bucket exists to bound.
        ip_guard.record_attempt(&state.db).await?;
        return Err(AppError::Validation(
            "Invalid or expired reset token".to_string(),
        ));
    };

    // The account is known from here, so the counter can be keyed by it as well as by the address.
    let owner: Option<(Uuid, String)> =
        sqlx::query_as("SELECT tenant_id, lower(email) FROM users WHERE id = $1")
            .bind(reset.user_id)
            .fetch_optional(&state.db)
            .await?;
    let owner_email = owner.as_ref().map(|(_, email)| email.as_str());
    let guard = attempt_guard::Guard::new(attempt_guard::SCOPE_RESET_TOKEN, owner_email, ip);
    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            account = %owner_email.map(attempt_guard::mask_email).unwrap_or_else(|| "***".into()),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "reset-password refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }

    // From here every refusal is one attempt on the ACCOUNT and the IP: same keys, one increment
    // each, and no double count with the IP-only path above.
    let owner_ref = owner
        .as_ref()
        .map(|(tenant_id, _)| (*tenant_id, reset.user_id));
    let audit_email = owner_email.unwrap_or("***");

    if reset.used {
        record_reset_failure(&state, &guard, audit_email, owner_ref).await?;
        return Err(AppError::Validation(
            "Token has already been used".to_string(),
        ));
    }

    if Utc::now() > reset.expires_at {
        record_reset_failure(&state, &guard, audit_email, owner_ref).await?;
        return Err(AppError::Validation("Token has expired".to_string()));
    }

    // A CLOSED account (kanban t_ae02611a, migration 153): a reset token minted BEFORE the closure
    // could otherwise write a fresh password into a closed account. Refused before the UPDATE and
    // before the token is marked used, so a refusal does not consume the one-shot token. Counted as
    // an attempt (it is not a success) but never as a way in.
    let closed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(reset.user_id)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        record_reset_failure(&state, &guard, audit_email, owner_ref).await?;
        return Err(AppError::ForbiddenReason(
            "This account was closed, so its password cannot be reset. Contact support if you want \
             it reopened."
                .into(),
        ));
    }

    // Hash the new password
    let salt = SaltString::generate(&mut rand::thread_rng());
    let password_hash = Argon2::default()
        .hash_password(req.password.as_bytes(), &salt)
        .map_err(|e| AppError::Internal(format!("Password hashing failed: {}", e)))?
        .to_string();

    // Update user password. A reset IS a password change, so it stamps `password_changed_at` exactly
    // like the profile change-password path (migration 065: tokens issued before it are invalidated).
    // It also CLEARS `password_undelivered` (kanban t_d841df4f): the customer now holds a password
    // they chose themselves, so the "choose your own password" door has nothing left to offer.
    sqlx::query(
        "UPDATE users SET password_hash = $1, password_changed_at = NOW(), \
         password_set_at = NOW(), password_undelivered = false, updated_at = NOW() \
         WHERE id = $2",
    )
    .bind(&password_hash)
    .bind(reset.user_id)
    .execute(&state.db)
    .await?;

    // Mark token as used
    // `used_at` (migration 293) makes "when was this consumed" a fact rather than an inference;
    // COALESCE keeps the first stamp if the row is somehow consumed twice by two doors.
    sqlx::query(
        "UPDATE password_resets SET used = true, used_at = COALESCE(used_at, NOW()) WHERE id = $1",
    )
    .bind(reset.id)
    .execute(&state.db)
    .await?;

    // A COMPLETED reset is proof of mailbox ownership, so it clears the SIGN-IN lock for this
    // account (rule 6 allows it, and the sign-in refusal sentence points people here). Only the
    // login scope's account key: this bucket's own counters, and the address's offence history,
    // stay exactly as they are.
    attempt_guard::Guard::new(attempt_guard::SCOPE_LOGIN, owner_email, ip)
        .clear_account(&state.db)
        .await?;

    Ok(Json(
        json!({"message": "Password has been reset successfully."}),
    ))
}

// ─────────────────────────── Sign-in address change (kanban t_bd31809e) ───────────────────────────
// THE SAME TWO-ARM CONTRACT the rest of the fleet ships — a port, not a new design:
//
//   POST /api/auth/email-change          authenticated; acts on the SESSION's own row. Writes ONE
//                                        pending `email_changes` row and mails a confirmation link
//                                        to the NEW address. `users.email` does NOT move.
//   POST /api/auth/email-change/confirm  anonymous by necessity: the token IS the credential the
//                                        customer just received, and a link opened in a browser
//                                        carries no session. Redeems that row's token, moves
//                                        `users.email`, refuses a replay.
//
// CoreSwift-CRM was the only app of the six with NEITHER arm, so a customer whose address changed
// had to ask support to move the account by hand while every sibling's customer did it themselves.
//
// Two properties make the request arm safe to expose on a profile screen: it writes the SESSION's own
// row (no path id to spoof, the rule `upload_avatar` follows), and the address only becomes the login
// identity once the person who controls that mailbox proves it — which is what stops a typo, or a
// hostile edit, from locking a customer out of their own account.

/// Sign-in address change — REQUEST body.
#[derive(serde::Deserialize)]
pub struct EmailChangeRequest {
    pub new_email: String,
}

/// Sign-in address change — CONFIRM body. The token IS the credential.
#[derive(serde::Deserialize)]
pub struct ConfirmEmailChangeRequest {
    pub token: String,
}

/// `POST /api/auth/email-change` — ask to move the caller's OWN sign-in address.
pub async fn request_email_change(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<EmailChangeRequest>,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    // The one validator every writer of `users.email` uses (`register` does the same). It normalises
    // (trim + lowercase) as well as validates, because the stored value must be the value that can
    // receive the link. Its reason is caller-safe, so it is surfaced as a 400 sentence.
    let new_email = email_addr::normalize(&req.new_email).map_err(AppError::BadRequest)?;

    let current: Option<(String, String, Uuid)> = sqlx::query_as(
        "SELECT email, name, tenant_id FROM users WHERE id = $1 AND is_active = true",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let (current_email, name, tenant_id) = current.ok_or(AppError::Unauthorized)?;

    if current_email.eq_ignore_ascii_case(&new_email) {
        return Err(AppError::BadRequest(
            "That is already your sign-in address".to_string(),
        ));
    }

    // Uniqueness is checked HERE so a clash reads as a sentence rather than a 500 out of the
    // `users_email_key` constraint, and again at confirm time because the address can be taken in
    // between. Active-only, matching every other dup check on this table. (`users_email_key` is
    // GLOBAL on this app, so the check is too — a second account cannot take the address either.)
    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email) = $1 AND is_active = true AND id <> $2 LIMIT 1",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest(
            "That address is already used by another account".to_string(),
        ));
    }

    // NOTHING IS WRITTEN FOR AN ADDRESS THAT CANNOT BE MAILED (parity with ADASwift, 2026-10-26).
    // The delivery layer refuses a fleet harness destination permanently (`communications::
    // providers::deliver_email`), so the row this handler would write could never be confirmed: the
    // customer's previous live request would be retired (`used = true`), an unconfirmable 2-hour row
    // would be left behind, and the answer would still tell them to check a mailbox that is never
    // written to. Decide BEFORE the retire/insert: same sentence, no writes, the real request lives.
    if crate::security::probe_addr::harness_domain(&new_email).is_some() {
        tracing::info!(
            email = %new_email,
            "email-change: reserved/harness address refused before any write; nothing sent, nothing stored"
        );
        return Ok(Json(json!({
            "status": "pending",
            "delivered": false,
            "new_email": new_email,
            "message": "This address is a reserved test address, so no mail was sent. Nothing has been changed."
        })));
    }

    let token = Uuid::new_v4().to_string();
    let expires_at = Utc::now() + chrono::Duration::hours(2);

    // ONE live request per account: retire the previous one before inserting the new one, so a
    // customer who mistyped once cannot redeem the older link afterwards.
    sqlx::query("UPDATE email_changes SET used = true WHERE user_id = $1 AND used = false")
        .bind(user_id)
        .execute(&state.db)
        .await
        .ok();

    sqlx::query(
        "INSERT INTO email_changes (user_id, new_email, token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(&new_email)
    .bind(&token)
    .bind(expires_at)
    .execute(&state.db)
    .await?;

    // The link lands on the confirm PAGE, which the app vhost answers with an exact-location rule
    // (`location = /confirm-email-change`). Without that rule the path falls through to the SPA
    // shell and bounces a signed-out visitor to /login.
    let link = format!(
        "{}/confirm-email-change?token={}",
        crate::email::APP_URL,
        token
    );
    let greeting = if name.trim().is_empty() {
        "there"
    } else {
        name.trim()
    };
    let vars = json!({
        "name": greeting,
        "new_email": new_email,
        "link": link,
        "token": token,
        "app_url": crate::email::APP_URL,
    });
    // `send_template_email` is this app's ONE queueing funnel. An Err means the message was never
    // handed over at all, so the pending row must not look redeemable.
    if let Err(e) =
        crate::email::send_template_email(&state.db, tenant_id, &new_email, "email_change", &vars)
            .await
    {
        tracing::error!(
            "email-change: the confirmation mail could not be handed over for {}: {}",
            new_email,
            e
        );
        sqlx::query("UPDATE email_changes SET used = true WHERE token = $1")
            .bind(&token)
            .execute(&state.db)
            .await
            .ok();
        return Err(AppError::BadRequest(
            "We could not send the confirmation link, so nothing was changed. Try again in a moment."
                .to_string(),
        ));
    }

    tracing::info!(
        user = %user_id,
        "email-change: pending move requested; the sign-in address is unchanged until the link is opened"
    );

    Ok(Json(json!({
        "status": "pending",
        "delivered": true,
        "new_email": new_email,
        "message": "Check the new address for a confirmation link. Your sign-in email stays the same until you open it.",
    })))
}

/// `POST /api/auth/email-change/confirm` — anonymous; the mailed token is the whole credential.
///
/// The row is CLAIMED in one statement (`used = false` -> `true` ... RETURNING), so two concurrent
/// opens cannot both win and a reload can never redeem twice. Nothing but that row's own `user_id`
/// is written: the token decides whose address moves, never a value in the request.
pub async fn confirm_email_change(
    State(state): State<AppState>,
    Json(req): Json<ConfirmEmailChangeRequest>,
) -> ApiResult<impl IntoResponse> {
    let token = req.token.trim().to_string();
    if token.is_empty() {
        return Err(AppError::BadRequest(
            "The confirmation link is missing its code".to_string(),
        ));
    }

    let claimed: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE email_changes SET used = true \
         WHERE token = $1 AND used = false AND expires_at > NOW() \
         RETURNING user_id, new_email",
    )
    .bind(&token)
    .fetch_optional(&state.db)
    .await?;
    let (user_id, new_email) = claimed.ok_or_else(|| {
        AppError::BadRequest("That confirmation link is invalid or has expired".to_string())
    })?;

    // The address may have been taken between the request and this confirmation.
    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email) = $1 AND is_active = true AND id <> $2 LIMIT 1",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest(
            "That address has since been used by another account, so nothing was changed"
                .to_string(),
        ));
    }

    let moved: Option<String> = sqlx::query_scalar(
        "UPDATE users SET email = $1, updated_at = NOW() WHERE id = $2 AND is_active = true \
         RETURNING email",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let moved = moved.ok_or_else(|| {
        AppError::BadRequest("That account is no longer active, so nothing was changed".to_string())
    })?;

    tracing::info!(
        "email-change: user {} moved its sign-in address to {}",
        user_id,
        moved
    );

    Ok(Json(json!({
        "status": "ok",
        "email": moved,
        "message": "Your sign-in address has been changed. Use it the next time you sign in.",
    })))
}

// ── Internal row types ──

#[derive(Debug, sqlx::FromRow)]
struct UserRow {
    id: Uuid,
    name: String,
    tenant_id: Uuid,
}

#[derive(Debug, sqlx::FromRow)]
struct PasswordResetRow {
    id: Uuid,
    user_id: Uuid,
    expires_at: chrono::DateTime<Utc>,
    used: bool,
}

pub async fn get_usage(
    State(state): State<AppState>,
    Extension(claims): Extension<crate::auth::models::Claims>,
) -> Result<Json<Value>, AppError> {
    let tid = uuid::Uuid::parse_str(&claims.aid)
        .map_err(|_| AppError::BadRequest("Invalid account".into()))?;
    let usage = crate::features::get_usage_json(&state.db, tid).await;
    Ok(Json(usage))
}

// ── CLOSE MY ACCOUNT (kanban t_ae02611a) ─────────────────────────────────────────────────────────
//
// CoreSwift was the LAST app of the six with no exit door. Until now the only way out was asking
// support to DELETE the user row — and the FK chain from `tenants`/`users` CASCADEs, so that
// deletion took the workspace's contacts, deals and history with it. A closure is therefore a
// STATE, never a delete (migration 153):
//
//   * `closed_at` records the decision, so the operator still sees the account and its data;
//   * `sessions_valid_from` — the account's SESSION LINE — is moved in the SAME statement, so every
//     token minted before the closure is refused at its next request by the boundary;
//   * every live personal/satellite API key is retired, because those are durable credentials that
//     the session line does not cover;
//   * `login`, `refresh`, `forgot-password` and `reset-password` refuse a closed account by name, so
//     neither a password nor a mailed link can quietly reopen it.

/// The sentence a closed account's owner is shown at every door. One string, so sign-in, refresh and
/// the reset arms cannot drift apart.
pub const ACCOUNT_CLOSED_LOGIN: &str = "This account was closed, so it can no longer be signed in \
     to. Its data is still held for the operator. Contact support if you want it reopened.";

/// The sign-in refusal for an account that has never spent its single-use "set your password" link
/// (David, 2026-12-14; fleet rule bus seq 5597). Plain words, never "wrong password": the stored
/// hash is a placeholder nobody was ever told, so until the link is used no password can open it.
pub const ACCOUNT_NO_PASSWORD_YET: &str = "This account has not chosen a password yet. Open the \
     single-use link we emailed you to set your password, or use \"Forgot password?\" to get a new \
     one. The link expires after seven days.";

/// `POST /api/auth/close-account` body — the owner's own decision to close their account.
#[derive(Debug, serde::Deserialize)]
pub struct CloseAccountRequest {
    pub password: String,
    /// The word the console asks them to type. Judged HERE as well as in the browser, so a bare API
    /// call cannot close an account with one careless request.
    pub confirm: String,
}

/// `POST /api/auth/close-account` — the signed-in owner closes their own account (2026-11-13).
///
/// The password is re-verified here exactly as a password change does: the bearer token proves who
/// is asking, but only the password proves the person holding the session is the owner.
///
/// Idempotent: closing an already-closed account answers the same `account_closed`. The UPDATE is
/// guarded by `closed_at IS NULL`, so two racing closes cannot both win and the second answers from
/// the row the first wrote.
pub async fn close_account(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CloseAccountRequest>,
) -> ApiResult<impl IntoResponse> {
    if !req.confirm.trim().eq_ignore_ascii_case("CLOSE") {
        return Err(AppError::BadRequest(
            "Type CLOSE to confirm closing the account".into(),
        ));
    }

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let row: Option<(String, bool, Option<chrono::DateTime<Utc>>, Uuid)> = sqlx::query_as(
        "SELECT password_hash, is_platform_admin, closed_at, tenant_id FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let (password_hash, is_platform_admin, closed_at, tenant_id) =
        row.ok_or_else(|| AppError::Unauthorized)?;

    if let Some(closed_at) = closed_at {
        return Ok(Json(json!({
            "status": "account_closed",
            "closed_at": closed_at,
            "message": "Your account is already closed. Every session and API key on it has been ended.",
        })));
    }

    // A platform operator account closes WORKSPACES; it is not a customer, and losing it from a
    // dashboard button would take the console away from the person who runs the install.
    if is_platform_admin {
        return Err(AppError::ForbiddenReason(
            "A platform operator account cannot be closed from this screen.".into(),
        ));
    }

    // ── A PROTECTED WORKSPACE'S SEAT CANNOT CLOSE ITSELF (2026-12-06) ─────────────────────────
    // The same rule the plan screen now applies (`cancel_subscription`): the platform's own
    // workspace and the portfolio companies are the owner's own businesses, not a customer's seat.
    // This door does more than change a plan row — it moves `sessions_valid_from` forward, which
    // ends EVERY session and API key on the account in one press (measured live 2026-12-06: a
    // workspace flagged `is_portfolio` closed its own login and was answered 200). A portfolio
    // business's owner login is not the customer's to end; those seats are managed deliberately
    // from the platform console. A normal customer still closes exactly as before.
    let protected: Option<(String, String, Option<bool>)> =
        sqlx::query_as("SELECT name, slug, is_portfolio FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?;
    if let Some((name, slug, is_portfolio)) = protected {
        // The hub's portfolio registry is the AUTHORITY (the same source `tenant_purge` trusts,
        // because `is_portfolio` covers only some companies); the flag and the platform slug are
        // the fallback for a company the registry has not mirrored yet.
        let registry_hit =
            crate::tenant_purge::portfolio_registry_hit(&state.db, tenant_id, &name, &slug).await?;
        if is_portfolio.unwrap_or(false)
            || slug == crate::billing::revenue::PLATFORM_TENANT_SLUG
            || registry_hit.is_some()
        {
            return Err(AppError::Conflict(format!(
                "The workspace '{name}' is the platform's own or a portfolio company, so its sign-in \
                 cannot be closed from this screen. Those seats are managed from the platform console."
            )));
        }
    }

    // A stored hash that is not a usable PHC string can verify no password at all: that is the
    // ordinary refusal, never a 500 naming the internal reason (same rule `verify_password` states).
    if !verify_password(&req.password, &password_hash)? {
        return Err(AppError::UnauthorizedReason(
            "Your password is incorrect".into(),
        ));
    }

    // ONE statement records the decision and moves the session line, so an account can never be
    // recorded closed while a token minted a moment earlier still works.
    //
    // The line is pushed ONE SECOND past the current second on purpose (the shape kanban t_a7117d0c
    // proved on FunnelSwift/IncentiveSwift). The boundary floors both sides to whole seconds and
    // deliberately ALLOWS a credential whose `iat` EQUALS the line — that generosity keeps the tab
    // that just changed its own password signed in, but on a CLOSURE it would be a hole: a token
    // minted in the same second as the close would survive it. Nothing can be minted in the future
    // and a closed account cannot sign in at all, so moving the line forward a second revokes every
    // token in existence without a live session being handed a fresh one — the console drops its own
    // token and returns to the sign-in screen.
    let closed_at: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE users SET closed_at = NOW(), \
                sessions_valid_from = date_trunc('second', NOW()) + interval '1 second', \
                updated_at = NOW() \
          WHERE id = $1 AND closed_at IS NULL \
      RETURNING closed_at",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    // A second close racing this one changed no row; answer from the row that won.
    let closed_at = match closed_at {
        Some(t) => t,
        None => {
            sqlx::query_scalar::<_, chrono::DateTime<Utc>>(
                "SELECT closed_at FROM users WHERE id = $1 AND closed_at IS NOT NULL",
            )
            .bind(user_id)
            .fetch_one(&state.db)
            .await?
        }
    };

    // Durable credentials are NOT covered by the session line, so they are retired explicitly.
    // Best-effort by design: the closure above is already committed, and a customer's right to
    // close outranks an audit detail — a failure is logged, never turned into a failed close.
    // `personal_api_keys` is the workspace key a customer mints in the console; `satellite_api_keys`
    // is the same key seen from a sibling app. Both are keyed by the USER, so a colleague's key on
    // the same workspace is untouched.
    match sqlx::query(
        "UPDATE personal_api_keys SET is_active = false, updated_at = NOW() \
          WHERE user_id = $1 AND is_active = true",
    )
    .bind(user_id)
    .execute(&state.db)
    .await
    {
        Ok(r) => tracing::info!(
            user = %user_id,
            revoked = r.rows_affected(),
            "account closed: live personal API keys retired"
        ),
        Err(e) => tracing::error!(
            error = %e,
            user = %user_id,
            "account closed: the account is closed and its sessions are dead, but its personal API \
             keys could not be retired"
        ),
    }
    match sqlx::query(
        "UPDATE satellite_api_keys SET is_active = false, updated_at = NOW() \
          WHERE user_id = $1 AND is_active = true",
    )
    .bind(user_id)
    .execute(&state.db)
    .await
    {
        Ok(r) => tracing::info!(
            user = %user_id,
            revoked = r.rows_affected(),
            "account closed: live satellite API keys retired"
        ),
        Err(e) => tracing::error!(
            error = %e,
            user = %user_id,
            "account closed: the account is closed and its sessions are dead, but its satellite API \
             keys could not be retired"
        ),
    }

    // A reset link minted BEFORE the closure is retired with it: `reset_password` also refuses a
    // closed account, so this is the belt to that brace, and it keeps the operator's audit clean.
    if let Err(e) =
        sqlx::query("UPDATE password_resets SET used = true WHERE user_id = $1 AND used = false")
            .bind(user_id)
            .execute(&state.db)
            .await
    {
        tracing::warn!(error = %e, user = %user_id, "account closed: outstanding reset tokens could not be retired");
    }

    tracing::info!(
        user = %user_id,
        closed_at = %closed_at,
        "account closed: closure recorded as a state and the session line moved"
    );

    Ok(Json(json!({
        "status": "account_closed",
        "closed_at": closed_at,
        "message": "Your account is closed. Every session and API key on it has been ended.",
    })))
}

// ── ERASE MY DATA (kanban t_48b65042) ────────────────────────────────────────────────────────────
//
// `close_account` above records a STATE: the rows stay and support can reopen. Erasure is the other
// half of the fleet standard (§3-§6, docs/account-closure-erasure-standard-2026-11-24.md) and is
// IRREVERSIBLE. Three proofs of personhood are demanded, in this order:
//
//   * the SESSION (`auth_middleware`) proves who is asking;
//   * the PASSWORD, re-verified here, proves the person holding the session is the owner — a stolen
//     tab must not be able to wipe a workspace;
//   * the typed word `DELETE`, judged HERE as well as in the browser, so a bare API call cannot
//     skip it.
//
// The route is on the session-authenticated group and appears in NEITHER `API_KEY_ROUTES` nor
// `INTERNAL_ROUTES` (pinned by `route_policy`'s tests), so no issued API key and no MCP tool can
// reach it — an agent holding a customer's key must not be able to end or wipe the account even if
// it is asked to. The destruction itself is delegated to the ONE writer, `tenant_purge
// ::erase_tenant`, which also copies the billing documents into `erasure_billing_retention` and
// writes the single `account_erasures` audit row.

/// `POST /api/auth/erase-data` body — the owner's own irreversible decision.
#[derive(Debug, serde::Deserialize)]
pub struct EraseDataRequest {
    pub password: String,
    /// The word the console asks them to type. Judged HERE as well as in the browser, so a bare API
    /// call cannot erase an account with one careless request.
    pub confirm: String,
}

/// `POST /api/auth/erase-data` — the signed-in owner destroys their workspace and its data.
pub async fn erase_data(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<EraseDataRequest>,
) -> ApiResult<impl IntoResponse> {
    if !req.confirm.trim().eq_ignore_ascii_case("DELETE") {
        return Err(AppError::BadRequest(
            "Type DELETE to confirm erasing the account and its data".into(),
        ));
    }

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let row: Option<(String, bool, Uuid, String)> = sqlx::query_as(
        "SELECT password_hash, is_platform_admin, tenant_id, email FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let (password_hash, is_platform_admin, tenant_id, email) =
        row.ok_or_else(|| AppError::Unauthorized)?;

    // The session's `aid` and the user's own workspace must agree: a token minted for another
    // workspace (impersonation-class credentials) must never be able to erase this person's data.
    let session_tenant = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    if session_tenant != tenant_id {
        return Err(AppError::ForbiddenReason(
            "This session is not signed in to the account this account belongs to.".into(),
        ));
    }

    // A platform operator account closes WORKSPACES; it is not a customer, and erasing the install's
    // own workspace from a dashboard button would take the console away from whoever runs it.
    if is_platform_admin {
        return Err(AppError::ForbiddenReason(
            "A platform operator account cannot be erased from this screen.".into(),
        ));
    }

    // A stored hash that is not a usable PHC string can verify no password at all: that is the
    // ordinary refusal, never a 500 naming the internal reason (same rule `verify_password` states).
    if !verify_password(&req.password, &password_hash)? {
        return Err(AppError::UnauthorizedReason(
            "Your password is incorrect".into(),
        ));
    }

    // Irreversible from here. The ONE writer copies the billing documents, writes the audit row and
    // deletes the workspace row in ONE transaction; every FK to `tenants` CASCADEs, which is what
    // ends this session, every other session, and every API key on the account.
    let report = crate::tenant_purge::erase_tenant(&state.db, tenant_id, user_id, &email).await?;

    tracing::info!(
        user = %user_id,
        tenant = %tenant_id,
        audit = %report.audit_id,
        billing_docs_kept = report.billing_documents_retained,
        "account erased: account and its data destroyed, billing documents retained"
    );

    Ok(Json(report.to_json()))
}

/// GET /api/session/check — is the caller holding a live session? 204 or 401, nothing else.
///
/// Exists for the WEB SERVER, not for the app: the guides and the onboarding page are static documents,
/// and a static request carries no Authorization header. So the console also writes the session token into
/// a cookie, and nginx asks this question with `auth_request` before serving any of them. Without it the
/// whole setup documentation is readable by anyone who guesses the URL — before anybody logs in
/// (David, 2026-11-26: "make sure none of that is before the login").
///
/// It answers a FACT only: a valid signature and an unexpired claim. It does not name the user and it
/// reveals nothing, so a 204 tells the server "let them in" and nothing more.
pub async fn session_check(
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
) -> crate::errors::ApiResult<axum::http::StatusCode> {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let cookie = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            raw.split(';')
                .filter_map(|kv| kv.trim().split_once('='))
                .find(|(k, _)| *k == "cs_token")
                .map(|(_, v)| v.trim().to_string())
        });
    let token = bearer.map(|s| s.to_string()).or(cookie);
    let Some(token) = token else {
        return Err(AppError::Unauthorized);
    };
    crate::auth::middleware::verify_token(&token, &s.config.jwt_secret)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
