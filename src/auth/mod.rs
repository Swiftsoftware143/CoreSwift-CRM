//! Authentication module — JWT-based auth with Argon2 password hashing.
//!
//! Provides register, login, refresh, logout, invite management, and current-user endpoints.
//! Users are "team members" belonging to an "account" (tenant in DB).

/// The single-use "set your password" link every new account is created with (David,
/// 2026-12-14; fleet rule bus seq 5597). Sign-up never mints or mails a password.
pub mod account_claim;
pub mod attempt_guard;
pub mod boundary;
/// The request's database tenant scope (kanban t_522c1af9) — see the module docs.
pub mod db_scope;
pub mod handlers;
pub mod middleware;
pub mod models;
pub mod platform_admin;
pub mod route_policy;
/// The ONE account-minting writer both the signup door and the machine (tag) door call
/// (kanban t_e968e9ad).
pub mod signup;
/// The workspace's own people: invite by email, the roster, removal (kanban t_5f314e9a). The ONE
/// seat writer, shared by the HTTP door and the automation webhook.
pub mod team;

// Re-export Claims for convenience (used by all modules)
pub use models::Claims;

use crate::AppState;
use axum::Router;

/// Build the auth router.
///
/// Two groups:
///   * public — `/register`, `/login`, `/refresh`, `/forgot-password`,
///     `/reset-password` (no token) plus `/me`, `/logout`, `/invites`, which
///     parse the `Authorization` header themselves via `extract_claims`.
///   * `auth_middleware`-guarded — `/invite` and `/me/usage` extract
///     `Extension<Claims>`, so the injecting middleware MUST run for them.
///     Without the layer the extractor rejects every caller with HTTP 500
///     ("Missing request extension: Extension of type Claims").
pub fn router(state: AppState) -> Router<AppState> {
    // Body-read deadline (kanban t_59745689): how long a request body may take to arrive before the
    // request is answered 408 with `Connection: close`. Mounted on both groups below.
    let body_deadline =
        crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs);

    let protected = Router::new()
        .route("/invite", axum::routing::post(handlers::create_invite))
        // ── TEAM SEATS (kanban t_5f314e9a) ────────────────────────────────────────────────────
        // The owner adds a teammate BY EMAIL: the server generates the password and mails it, and
        // the person signs in to the shared inbox. `GET .../members` is readable by every signed-in
        // member (the Inbox's assignment picker is the same list); the invite and the removal are
        // owner/admin only, enforced in the handlers from the SESSION's tenant.
        .route("/team/invite", axum::routing::post(team::invite_member))
        .route("/team/members", axum::routing::get(team::list_members))
        .route(
            "/team/members/:id",
            axum::routing::delete(team::remove_member),
        )
        // The web server asks this before serving a static guide (session from a cookie, not a header).
        .route(
            "/session/check",
            axum::routing::get(handlers::session_check),
        )
        .route("/me/usage", axum::routing::get(handlers::get_usage))
        // The way back in when signup MINTED a password and the mail carrying it did not go out
        // (kanban t_d841df4f). Authenticated like every other act on the caller's own account: the
        // token the signup response already carried IS the credential, and the one-shot
        // `users.password_undelivered` latch bounds the offer. Deliberately NOT public — it is on
        // this guarded group, so the boundary refuses an anonymous caller before the handler runs.
        .route(
            "/initial-password",
            axum::routing::post(handlers::set_initial_password),
        )
        // Ask to move the caller's OWN sign-in address (kanban t_bd31809e). Authenticated like every
        // other act on the caller's own account — the handler reads the user id from the SESSION, so
        // there is no path id to spoof — and the address only moves when the link mailed to it is
        // opened, which is the CONFIRM arm below.
        .route(
            "/email-change",
            axum::routing::post(handlers::request_email_change),
        )
        // CLOSE MY ACCOUNT (kanban t_ae02611a, migration 153). Authenticated like every other act on
        // the caller's own account — the handler reads the user id from the SESSION, so there is no
        // path id to spoof — and the password in the body is re-verified server-side. A closure is a
        // STATE, never a delete: the workspace keeps its contacts, deals and history.
        .route(
            "/close-account",
            axum::routing::post(handlers::close_account),
        )
        // ERASE MY DATA (kanban t_48b65042, fleet standard §3-§6): irreversible destruction of the
        // workspace and its data. On THIS guarded group on purpose — the session is the only
        // credential — and deliberately absent from `API_KEY_ROUTES` / `INTERNAL_ROUTES`, so no
        // issued key and no MCP tool can reach it. The handler re-verifies the password and the
        // typed word DELETE itself; `tenant_purge::erase_tenant` owns the destruction.
        .route("/erase-data", axum::routing::post(handlers::erase_data))
        // SIGN OUT OF ALL DEVICES (2026-12-09). The caller's OWN account, always: the handler reads
        // the user id from the verified bearer, so there is no path id to spoof and no way to reach
        // another person's sessions. It moves the account's session line (`users.sessions_valid_from`)
        // one second past now, which is the column `auth_middleware` already judges every credential
        // against — so this is a session control on the existing mechanism, not a second one. On this
        // guarded group like every other act on the caller's own account, and absent from
        // `API_KEY_ROUTES` / `INTERNAL_ROUTES` for the same reason as the exit doors: a machine
        // credential must not be able to end a human's sessions.
        .route("/logout-all", axum::routing::post(handlers::logout_all))
        // INNERMOST, deliberately: `auth_middleware` is applied below (a later `.layer()` is
        // OUTERMOST in axum) so it stays outside the deadline. An unauthenticated request with a
        // declared body is answered 401 at once without its body ever being read, and a declared
        // body is never buffered before the credential has been checked.
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::auth_middleware,
        ));

    // The public group reads bodies too (/register, /login, /refresh, /forgot-password,
    // /reset-password all take a `Json` payload), and a stranger can reach every one of them.
    // PASSWORD RECOVERY — its own group. Split out of `public` because these two routes SEND AN EMAIL
    // and are throttled by the attempt guard in their OWN buckets (`auth::attempt_guard`, 5 requests
    // / 15 min per account and per IP), so hammering reset can never lock sign-in and hammering
    // sign-in can never lock reset (kanban t_7be42aa6). The old per-IP governor limiter that used to
    // sit on this group was retired with that change — see the note below.
    let password = Router::new()
        .route(
            "/forgot-password",
            axum::routing::post(handlers::forgot_password),
        )
        .route(
            "/reset-password",
            axum::routing::post(handlers::reset_password),
        )
        // The per-IP volume limiter that used to sit here (`password_rate_limit_middleware`,
        // 3 per 15 min) is RETIRED (kanban t_7be42aa6): the in-app attempt guard now owns this
        // surface, in its own buckets, and it is strictly stronger — per ACCOUNT as well as per IP,
        // with increasing backoff, an audit line and the human sentence. Keeping the old limiter in
        // front would have answered the 4th request with a generic "Too many requests" and hidden
        // the attempt limit entirely, which is exactly the defect this card closes.
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ));

    let public = Router::new()
        .route("/register", axum::routing::post(handlers::register))
        .route("/login", axum::routing::post(handlers::login))
        .route("/refresh", axum::routing::post(handlers::refresh))
        .route("/logout", axum::routing::post(handlers::logout))
        // The credential-guessing surface: login/register/refresh. This is the limiter that stops
        // password guessing, and it is a SEPARATE bucket from password recovery on purpose — one reset
        // request must not eat a caller's login allowance.
        .layer(axum::middleware::from_fn_with_state(
            state.rate_limiter.clone(),
            crate::rate_limiter::auth_rate_limit_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ));

    // THE CONSOLE'S IDENTITY READ IS NOT A CREDENTIAL-GUESSING DOOR. `/me` is the call every console
    // boot makes to learn who is signed in, and `/invites` is the Team screen's read. They used to sit
    // in the group above, so they spent the 5-per-minute login budget: MEASURED live 2026-11-21, six
    // authenticated `GET /api/auth/me` calls inside one minute answered `200 ×5` then `429 ×3`, i.e. a
    // morning where a whole office signs in from one address left later arrivals with no identity
    // answer at all (and the console hides sections it cannot attribute). Neither route can guess a
    // password: each parses a bearer token the handler verifies, and without one the boundary refuses
    // 401. They carry the body deadline and the general API limiter (600/min credentialed, 120/min
    // anonymous, `rate_limiter::api_rate_limit_middleware`) — the same shape, and the same argument,
    // as the email-confirm arm below.
    let session_reads = Router::new()
        .route("/me", axum::routing::get(handlers::me))
        .route("/invites", axum::routing::get(handlers::list_invites))
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ));

    // The sign-in address change's SECOND arm (kanban t_bd31809e). The customer opens the mailed link
    // in a browser and carries NO session — the token in the address IS the credential — so this route
    // must answer anonymously and is named in `route_policy::PUBLIC_ROUTES`. It gets the body deadline
    // but deliberately NOT the credential-guessing limiter: the link is often opened from a shared
    // office IP that has already spent its login allowance, there is nothing to guess (a 122-bit uuid
    // token) and no mail to bomb, and a redeemed token is refused by the CLAIM itself, not a counter.
    let email_confirm = Router::new()
        .route(
            "/email-change/confirm",
            axum::routing::post(handlers::confirm_email_change),
        )
        .layer(axum::middleware::from_fn_with_state(
            body_deadline,
            crate::body_deadline::body_read_deadline_middleware,
        ));

    Router::new()
        .merge(public)
        .merge(session_reads)
        .merge(password)
        .merge(protected)
        .merge(email_confirm)
}
