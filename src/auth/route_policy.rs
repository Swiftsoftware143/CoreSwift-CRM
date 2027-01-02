//! Default-deny routing for the mounted surface (kanban t_d8d782f2), precedent
//! `FunnelSwift/src/auth/route_policy.rs` @c997a45 and
//! `IncentiveSwift/src/security/route_policy.rs` @47c909a4.
//!
//! # The rule
//!
//! **A mounted route is PRIVATE unless it appears in one of the three lists below.** CoreSwift-CRM
//! had no global gate: 40 module routers each mounted their own `auth::middleware::auth_middleware`
//! layer and the rest relied on the handler remembering to check something. That is a class of
//! default-allow — a module that forgets the layer, or a route added to a module that has none, is
//! anonymous until somebody notices. [`crate::auth::boundary::require_credential`] is now the single
//! boundary every guarded path passes through, and it reads only this module.
//!
//! # The census (measured 2026-10-06, from source, then verified live with an anonymous probe)
//!
//! ```text
//!   361 mounted `.route(..)` calls / 272 distinct paths  (the 52 `nest(..)` targets resolved
//!        recursively, plus the 15 mounts main.rs makes itself), and one `nest_service("/")`
//!        for the SPA
//!   349 mounts on /api/** (a path mounted once per method or per verb pair appears more than
//!        once here; the distinct path count is 272 for the whole tree)
//!    12 mounts at the root: 9 inbound receivers + /track/:slug + two /s/:tenant_id/** duplicates
//!
//!   +2 routes / +2 paths since (2026-10-06, account matching — migration 113): 363 mounted
//!        `.route(..)` calls / 274 distinct paths over 53 nests, 351 mounts on /api/**. Both new
//!        mounts (`/api/account-match/resolve`, `/api/account-match/duplicates`) were measured live
//!        with NO credential and each answered 401, i.e. private by default like the rest — they are
//!        on no allowlist, which is the whole decision.
//!
//!   +2 mounts / +2 paths since (2026-10-08, kanban t_87b857f8), the profile surface: the
//!        anonymous profile-picture read `GET /api/avatars/:user_id` — an `<img src>` carries no
//!        token, so it joins the branding logo on PUBLIC_ROUTES and returns only the bytes that user
//!        uploaded, keyed by an unguessable uuid — plus its authenticated twin `POST
//!        /api/profile/avatar` inside the profile router, which stays private. Now 367 mounted
//!        `.route(..)` calls, 355 mounts on /api/** (the doc's older 363/351 numbers predate the
//!        routes added before this one).
//!
//!   +1 mount / +1 path since (2026-10-10, kanban t_ac2fe688), the panel mass-delete:
//!        `POST /api/admin/tenants/bulk-delete` on the platform-admin router, the console's
//!        "Delete selected" control. Private by default — it is on no allowlist, and every arm was
//!        measured live: anonymous 401, a signed-in tenant `owner` 403, and the caller's own
//!        workspace / a portfolio row each answered 200 carrying a per-id refusal reason. Now 368
//!        mounted `.route(..)` calls, 356 mounts on /api/**.
//!
//!   -2 mounts since (2026-10-14, kanban t_f6bb2958), the embeddable support widget: the two
//!        public widget arms were mounted INSIDE the router that main.rs nests at `/api/widgets`,
//!        so they were reachable only at the DOUBLED non-canonical `/api/widgets/widgets/...` while
//!        the `/s/...` URL `POST /api/widgets` advertises answered 404. Both arms now live in
//!        `support_widgets::public_router`, merged at the ROOT next to the ticket routes, and both
//!        allowlist entries went with the mounts. Now 367 mounted `.route(..)` calls, 355 mounts on
//!        /api/** — and the public widget surface is a SERVED surface (below), not an entry here.
//!
//!   +1 mount / +1 path since (2026-10-29, kanban t_d841df4f), the failed-mail signup door:
//!        `POST /api/auth/initial-password` on the auth router's GUARDED group — the customer whose
//!        credentials mail never left sets the first password they will ever know, using the token
//!        the signup response already carried. Private by default (on no allowlist), so the two
//!        lists are untouched; measured live with no credential: 401. Now 368 mounted
//!        `.route(..)` calls (367 before this mount), 356 mounts on /api/**.
//!
//!   +1 mount / +1 path since (2026-10-30, kanban t_c5bec49c), the email-branding preview:
//!        `GET /api/account/branding/preview-body` on the account router, next to the logo writers.
//!        It answers with the message this workspace's branding produces, RENDERED by the mail path
//!        and not sent, so the console's Preview card stops mirroring `Branding::header_html` in
//!        JavaScript. The recipient fields come from the caller's own `users` row (never the
//!        request), and it is on no allowlist — private by default, measured live with no
//!        credential: 401. Now 369 mounted `.route(..)` calls, 357 mounts on /api/**.
//!
//!   +2 mounts / +2 paths since (2026-11-06): (a) kanban t_90845bc1, the branding preview SEND —
//!        `POST /api/account/branding/preview` on the account router, beside the renderer above. It
//!        mails the SAME rendered message to the CALLER'S OWN address — read from their `users` row,
//!        with no body and no recipient field, so it cannot be pointed at a third party — through
//!        the one queueing funnel (`outbound_messages`), because the pane proves what the mailer
//!        BUILDS and only an inbox proves what a customer's client RENDERS. Private by default, on
//!        no allowlist, measured live with no credential: 401. (b) `POST /api/public/support-request`
//!        (commit b741a10, the locked-out-customer form, PUBLIC_ROUTES) landed without moving this
//!        census, so it is recorded here to keep the pinned numbers honest. Now 371 mounted
//!        `.route(..)` calls, 359 mounts on /api/**.
//!
//!   +1 mount / +1 path since (2026-11-07, kanban t_53de22f5), the contact-page ANSWER read:
//!        `POST /api/public/support-answer` (commit 396c0cd — the person who wrote from the contact
//!        page reads the team's reply, matched on the reference they were given plus the address
//!        they filed with). It is mounted in `main.rs` itself, beside the filing arm, behind the
//!        body-read deadline, and named in PUBLIC_ROUTES. It shipped WITHOUT moving this census,
//!        which left both the documented numbers and the test that pins them one behind the tree —
//!        the standard gate is fmt/check/clippy and never runs `cargo test`, so nothing caught it.
//!        Re-counted from source at HEAD 895e482 / eead91b: 373 mounted `.route(..)` calls, 361
//!        mounts on /api/** (373 = 361 /api + the 12 root-level mounts; the 373rd/361st is
//!        `GET /api/billing/readiness`, the payment-readiness read the operator dashboard asks,
//!        kanban t_f11f71fb — a PROTECTED mount on the billing router, platform-admin gated inside
//!        the handler and therefore deliberately absent from PUBLIC_ROUTES). Measured live on
//!        127.0.0.1:8084 with NO credential: an empty JSON body answers 422 (missing field
//!        `ticket_id`) and a body with no content type answers 415 — i.e. the global layer lets it
//!        through exactly as PUBLIC_ROUTES declares, and it is not a 401 by accident.
//!
//!   +15 routes / +15 mounts (2026-11-11, the inbox's own records — B204/B205/B211): the private
//!        email router gained /messages, /messages/counts, /messages/drafts,
//!        /messages/:id (get/patch/delete), /messages/:id/ticket, /messages/:id/reply,
//!        /messages/:id/summarize, /members, /addresses, /folders, /folders/action, /labels,
//!        /labels/:id, /labels/:id/apply and /domains/:id/records. Every one is a tenant data
//!        surface, so none is named in PUBLIC_ROUTES: measured anonymous they answer 401.
//!        Re-counted from source now: 389 mounted `.route(..)` calls, 377 mounts on /api/**
//!        (389 = 377 /api + the 12 root-level mounts). The count is pinned by
//!        `the_census_shape_is_what_the_docs_say`.
//!
//!   +2 mounts / +2 paths (2026-11-11, kanban t_bd31809e), the sign-in address change: the request
//!        arm `POST /api/auth/email-change` on the auth router's GUARDED group (private by default, on
//!        no allowlist, measured live with no credential: the boundary answers
//!        `{"error":"Authentication required"}`) and its confirm twin
//!        `POST /api/auth/email-change/confirm`, anonymous by necessity and named in
//!        [`PUBLIC_ROUTES`] — the token in the mailed link IS the credential.
//!        RE-MEASURED from source, not incremented: this tree actually carried 391 mounted
//!        `.route(..)` calls / 379 on /api** BEFORE this card, i.e. two mounts more than the 389/377
//!        the census had pinned (the drift the paragraph above describes, repeated — the gate never
//!        runs `cargo test`, so nothing caught it). With these two mounts the measured counts are
//!        393 mounted `.route(..)` calls and 381 mounts on /api** (393 = 381 /api + the 12
//!        root-level mounts), and those are what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +2 mounts (2026-11-11, kanban t_b671a0f7), the company signature: `GET|PUT
//!        /api/private-email/signature` (Compose's preview + one mailbox's own choice) and
//!        `GET|PUT /api/private-email/signature/workspace` (the ONE writer of the workspace
//!        default). Both sit on the private-email router, i.e. behind the same auth middleware as
//!        every sibling there, so neither joins an allowlist. The census pin was RE-MEASURED
//!        again rather than incremented: with a `+` on top of a pin that had already drifted, the
//!        source holds 402 mounts / 389 on /api** (the test's own extractor resolves 398 / 386 —
//!        it cannot see four mounts the tokenizer does; both numbers are stated so the next reader
//!        does not "fix" one into the other).
//!
//!   +1 mount (2026-11-24, kanban t_990c386e — re-pinned by t_e9ab0027 because the gate does not run
//!        `cargo test`, so the merge that added the automation rule-engine routes shipped without
//!        moving this pin): one more `/api` mount on the automation surface. The extractor now
//!        resolves 561 mounted `.route(..)` calls / 547 on /api** (strategy unchanged: re-measured
//!        from the tree, never incremented).
//!
//!   +3 mounts / +3 paths (2026-11-25, kanban t_856aaef9 — the pin above had drifted again): the
//!        booking page's own PAYMENT step. `GET /api/booking/calendars/:id/payment-wiring` (what the
//!        owner pastes into their provider), its rotate arm
//!        `POST /api/booking/calendars/:id/payment-wiring/rotate`, and the provider's reporting
//!        receiver `POST /api/public/booking/payments/:provider` (named in [`PUBLIC_ROUTES`] — the
//!        provider's own signature is the credential). All three sit on `/api**`, so the root-level
//!        count is unchanged. RE-MEASURED from the tree with this extractor, never incremented:
//!        564 mounted / 550 on /api** / 14 root-level.
//!
//!   +3 mounts / +3 paths (2026-11-25, kanban t_856aaef9): the ADDRESS REDIRECTS router, shipped in
//!        cb7e3ca ("Redirects for every address an owner has") and INVISIBLE to this census until it
//!        joined `NESTS` — `main.rs` nested it, but a mount the table cannot see is a surface nobody
//!        reviews (and the count stayed where it was while the product grew, which is how the drift
//!        above went unnoticed). The three arms on `/api/domain-redirects` are the owner's own
//!        address list (GET), the save (PUT) and the remove (DELETE by host). Session-only: the
//!        router attaches `auth_middleware` itself and joins no allowlist, so a stranger and an
//!        issued key are both refused. Measured 567 mounted / 553 on /api** / 14 root-level.
//!
//!   +1 mount (2026-11-11, kanban t_5d1d6d31, pinned here because the pin had gone stale): the
//!        billing screen's one-read bill, `GET /api/billing/summary` (the single amount due, the
//!        one open plan line, and the line that ended on the last change). It sits on the billing
//!        router behind the same auth middleware as every sibling, so it joins no allowlist. The
//!        extractor now resolves 399 mounted / 387 on /api**.
//!
//!   RE-MEASURED (2026-11-11, kanban t_f75da95f): no product change, the INSTRUMENTS were wrong.
//!        The SendGrid receiver (kanban t_04db9228) was mounted as a nest of an INLINE
//!        `axum::Router::new()`, which neither census can follow: its leaf `.route("/inbound/:token",
//!        ..)` was read as a ROOT-level mount and the real path,
//!        `POST /api/v1/webhooks/sendgrid/inbound/:token`, never appeared — so the allowlist check
//!        failed on a route that DOES mount, and the root count carried a mount that does not exist.
//!        Fixing that exposed the rest of the gap recorded two paragraphs above: `/api/workspaces`
//!        has been mounted since c130701 but was missing from this module's `NESTS` table, which is
//!        why the extractor resolved fewer routes than `scripts/route-census.py`. Both were fixed in
//!        the instruments — the receiver is now the named `webhook_handler::sendgrid_router`, and
//!        the workspaces nest is in `NESTS` — never by moving an assertion to fit. At the SendGrid
//!        commit the extractor resolved 400 mounts (387 on /api**, 13 at the root, one of them the
//!        phantom above); it now resolves 403 mounted `.route(..)` calls, 391 on /api**, 12 at the
//!        root, 314 distinct paths, and the script agrees path for path (it prints one extra row:
//!        the SPA `nest_service("/*")`). The three routes this measurement added to the count — and
//!        the one it relocated from the root to its real path — all mount: `GET|POST
//!        /api/workspaces`, `PATCH|DELETE /api/workspaces/:id` and
//!        `POST /api/workspaces/:id/default` (anonymous: 401 "Authentication required" — mounted
//!        and private by default, on no allowlist), and the SendGrid receiver (anonymous with a
//!        multipart body: 401 "inbound webhook refused", i.e. the allowlisted handler answered,
//!        not a 404). These numbers are what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +1 mount (2026-11-20, mail readiness gate): `GET /api/private-email/readiness`. A feature that
//!        needs mail asks it before doing anything, so the answer has to come from the server that will
//!        actually send: per lane (ordinary mail, automation, inbound) it names the identity, whether it
//!        is ready, the reason and the next action. It sits on the private-email router behind the same
//!        auth middleware as every sibling there, so it joins no allowlist. The extractor resolves
//!        **529 mounted `.route(..)` calls / 515 on /api** (529 = 515 /api + the 14 root-level mounts),
//!        which is what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +1 mount (2026-11-20, booking readiness): `GET /api/booking/calendars/:id/readiness`. A calendar with no
//!        bookable resource or no opening hours is a public link that offers nothing, and from the owner's side
//!        that is indistinguishable from a broken product, so the screen asks the server what a customer would
//!        actually find. Behind the booking router's usual auth. The extractor resolves **531 mounted
//!        `.route(..)` calls / 518 on /api** (532 = 518 /api + the 14 root-level mounts).
//!
//!   +1 mount (2026-11-12, kanban t_f919924f), THE FILE A MESSAGE CARRIED: `GET
//!        /api/private-email/messages/:id/attachments/:attachment_id`. It sits on the private-email
//!        router behind the same auth middleware as every sibling, so it joins no allowlist: it
//!        resolves the file through the CALLER'S account AND the message, and is measured anonymous
//!        answering 401. The two send routes that now accept base64 file parts keep their mounts and
//!        only gain a scoped `DefaultBodyLimit`. The extractor resolves 413 mounted
//!        `.route(..)` calls / 401 on /api** (413 = 401 /api + the 12 root-level mounts), which is
//!        what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +1 mount (2026-11-12, kanban t_0b19a3cc, workspace switcher): `POST
//!        /api/workspaces/:id/switch` — the session re-mint that moves the caller between the
//!        account's workspaces. It sits on the workspaces router behind the same auth middleware,
//!        joins no allowlist (a bearer token is required), and is measured anonymous answering 401.
//!        The extractor resolves 414 mounted `.route(..)` calls / 402 on /api** (414 = 402 /api +
//!        the 12 root-level mounts), which is what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +2 mounts (2026-11-13, kanban t_ae02611a), CLOSE MY ACCOUNT: `POST /api/auth/close-account` on
//!        the auth router's GUARDED group (the caller's own row, read from the SESSION, with the
//!        password re-verified in the handler) and its fleet-contract alias `POST
//!        /api/v1/auth/close-account`, mounted once in `main.rs` with the SAME handler and the same
//!        `auth_middleware` because this app's customer auth lived under `/api/auth/*` and no
//!        /api/v1 auth tree existed then. (2026-11-26, David: that single alias was superseded by
//!        mounting the WHOLE auth router at `/api/v1/auth`, so `close-account` now rides that
//!        tree's guarded group and `main.rs` carries no standalone route for it.) Neither prefix
//!        joins an allowlist: both are measured anonymous answering 401 "Authentication required",
//!        i.e. the boundary refused before the handler ran.
//!        The extractor now resolves 424 mounted `.route(..)` calls / 412 on /api** (424 = 412 /api
//!        + the 12 root-level mounts), and those are what the census test pins. The last +8 are the
//!        data-mapping surface (`/api/data-mapping/*`, migration 155).
//!
//!   +2 mounts (2026-11-16, kanban t_e2ec5452), THE CUSTOMER'S OWN DATA COPY: `GET
//!        /api/account/export` on the account router (the customer's own copy of the workspace, one
//!        JSON document, account read from the token) and its fleet-contract alias `GET
//!        /api/v1/account/export`, mounted once in `main.rs` with the SAME handler and the same
//!        `auth_middleware`, because the other five apps all answer the /api/v1 path. Neither joins
//!        an allowlist: measured anonymous, both answer 401 "Authentication required" — the
//!        boundary refused before the handler ran. The extractor now resolves 472 mounted
//!        `.route(..)` calls / 460 on /api** (472 = 460 /api + the 12 root-level mounts), and those
//!        are what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +3 mounts (2026-11-20, kanban t_44c1aaa4), MULTI-CURRENCY: the rate table's read and manual
//!        refresh on the deals router (`GET /api/deals/fx-rates`, `POST /api/deals/fx-rates/refresh`
//!        — session JWT, admin for the refresh) and the scheduler's arm
//!        `POST /api/internal/fx-rates/refresh`, which demands the shared `x-internal-key` at the
//!        boundary (named in [`INTERNAL_ROUTES`]) and again in its handler. The extractor now
//!        resolves 520 mounted `.route(..)` calls / 506 on /api** (520 = 506 /api + the 14
//!        root-level mounts), and those are what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +1 mount (2026-11-20, kanban t_e2017eb0), THE TELNYX INBOUND SIGNING KEY:
//!        `GET|PUT /api/admin/telnyx-config` — the operator's second way in for the ACCOUNT Ed25519
//!        public key that both public Telnyx receivers verify deliveries with (before it, that key
//!        existed only as `TELNYX_PUBLIC_KEY` in the deploy environment, so inbound calls and SMS
//!        could not be turned on without a root file edit and a restart). It sits on the
//!        admin_actions protected branch, i.e. behind `auth_middleware` AND the router-wide
//!        platform-admin gate, so it joins no allowlist; measured anonymous it answers 401
//!        "Authentication required". The extractor now resolves 528 mounted `.route(..)` calls /
//!        514 on /api** (528 = 514 /api + the 14 root-level mounts), and those are what
//!        `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +2 mounts (2026-12-01, kanban t_c38041bf), ACCOUNT-LEVEL ANTI-SPAM RULES: `GET|POST
//!        /api/private-email/spam-rules` and `PATCH|DELETE /api/private-email/spam-rules/:id` on the
//!        private-email router, i.e. behind the same auth middleware as every sibling there, so
//!        neither joins an allowlist (a member may read, only an owner/admin may write — enforced in
//!        the handlers, measured anonymous answering 401). The one verdict function
//!        (`private_email::spam_rules::evaluate`) is called once per inbound delivery, before the
//!        message row is written, so a blocked message takes the SAME arm the provider-spam verdict
//!        already takes. RE-MEASURED from the router, never incremented: `mounted_routes()` now
//!        resolves 650 mounted `.route(..)` calls / 633 on /api** (650 = 633 /api + the 17
//!        root-level mounts) — the 647 the pin carried was already one low before this card, the
//!        drift the paragraphs above describe. Those are what
//!        `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +2 mounts / +2 paths (2026-12-01, kanban t_19c299dd), IMAP INBOUND RETRIEVAL: `PUT
//!        /api/private-email/boxes/:id/imap` (save the mailbox's own server + credential and switch
//!        the inbound mode) and `POST /api/private-email/boxes/:id/imap/test` (connect, log in,
//!        SELECT INBOX, answer the server's own counts or its own refusal sentence). Both sit on the
//!        private-email router behind the same auth middleware as every sibling, so neither joins an
//!        allowlist, and both handlers refuse anyone who is not an owner/admin of the account
//!        (another account's box id answers 404). RE-MEASURED from the router: `mounted_routes()`
//!        now resolves 652 mounted `.route(..)` calls / 635 on /api** (652 = 635 /api + the 17
//!        root-level mounts), which is what `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +2 mounts (2026-12-09), SIGN OUT OF ALL DEVICES: `POST
//!        /api/auth/logout-all` and its fleet-contract alias `/api/v1/auth/logout-all` (the whole
//!        auth router is mounted at both prefixes, so one new route adds TWO mounts), on the auth
//!        router's GUARDED group — session only, the caller's own account read from the verified
//!        bearer, so there is no path id to spoof. It moves the account's existing session line
//!        (`users.sessions_valid_from`, the column `auth_middleware` already judges every credential
//!        against), so it is a control on the one mechanism, not a second one; it joins no allowlist
//!        and no API_KEY/INTERNAL arm. RE-MEASURED at the time of this entry: `mounted_routes()`
//!        resolved 755 mounted `.route(..)` calls / 733 on /api** (755 = 733 /api + the 22
//!        root-level mounts); the pin has moved since as later routes landed, and the census test's
//!        newest entry carries the current total.
//!
//!   live, with NO credential, against 127.0.0.1:8084:
//!   324 of the 347 /api mounts THAT EXISTED WHEN THIS CENSUS WAS TAKEN answered 401 (or 405) —
//!        the per-module gate was doing its job. The two /api routes added since (kanban
//!        t_e968e9ad: `/api/admin/provisioning-config` and
//!        `/api/v1/internal/provision-free-account`) were measured the same way and each answered
//!        401 anonymous; both are named in the lists below
//!    50 deliberate anonymous entries  -> PUBLIC_ROUTES  (47 /api + 3 /inbound) — COUNTS ARRAY
//!        ENTRIES: measured 27 (24 /api + 3 /inbound) before the confirm arm above was added,
//!        i.e. one more than the 26 this line used to claim, and 30 after the hosted calendar
//!        address added its two public arms (kanban t_8457bfef), and 31 after the per-calendar
//!        path added `/api/public/calendar/site/:slug` (kanban t_d4ac5433), and 44 once the
//!        receivers, portals and opt-out arms below were counted in full — plus 6 on 2026-11-26
//!        for the fleet-standard `/api/v1/auth/*` prefix (the SAME six anonymous doors the
//!        `/api/auth/*` tree already had, mounted a second time) = 50
//!    service-to-service entries      -> INTERNAL_ROUTES (all /api, reached with the shared key)
//!    dual-credential entries         -> DUAL_CREDENTIAL_ROUTES (`/api/v1/webhooks/purchase`: the
//!        shared key OR the workspace's own issued key — kanban t_7006ae48)
//!    issued-API-key entries          -> API_KEY_ROUTES  (/api/external/**, /api/data-mapping/events,
//!        and the custom-object REST + MCP surface — the one class that also accepts a console JWT,
//!        decided in `custom_objects::authenticate`)
//!    11 served surfaces outside the boundary: the SPA mount, /track/:slug, the eight
//!        /s/:tenant_id/** support-portal mounts and the two /s/:tenant_slug/widgets/** embed-widget
//!        mounts
//! ```
//!
//! **Two routes are deliberately in NONE of those lists**: `POST /api/auth/close-account` and
//! `POST /api/auth/erase-data` — a customer's own exit doors. They are session-only by design
//! (fleet standard docs/account-closure-erasure-standard-2026-11-24.md §3): a password is
//! re-verified in the handler and the typed word `CLOSE` / `DELETE` is judged there, so no issued
//! API key and no MCP tool can end or wipe an account. Pinned by
//! `closure_and_erasure_are_session_only_and_never_reachable_by_an_agent` below.
//!
//!
//! **No route was found answering an anonymous caller by accident.** Every anonymous path is a
//! deliberate surface (a signup entry point, a public catalogue, a path-keyed receiver, a support
//! portal page). This app's contribution is therefore structural, and it closes three default-allow
//! shapes rather than a live leak:
//!
//! 1. `auth::middleware::auth_middleware` carried a blanket bypass —
//!    `if path.ends_with("/internal") || path.contains("/internal/") { next.run(req) }` — so ANY
//!    route whose path merely contains `/internal/` skipped the JWT check and was anonymous until
//!    its author remembered an `x-internal-key` check of their own. All 14 current handlers do
//!    check it (measured live: 8 answer 401 with the handler's own body, 6 deserialize the body
//!    first and answer 422 — i.e. an anonymous caller provably reaches the handler code). The 14
//!    routes are now NAMED in [`INTERNAL_ROUTES`] and the shared key is demanded at the boundary,
//!    so the fifteenth route under that prefix is private by default.
//!    The census above was taken over the 14 routes that existed then; the account door
//!    `POST /api/v1/internal/provision-free-account` joined the list after it (kanban t_e968e9ad)
//!    and verifies the same shared key in its own handler, so the count below is 17 (the last is
//!    the currency-rate refresh `POST /api/internal/fx-rates/refresh`, kanban t_44c1aaa4) and a route
//!    added under this prefix without an entry here stays private by default.
//! 2. `/inbound/**` was outside any boundary at all (a root-level `nest`, no middleware, the key in
//!    the path). It is now inside [`is_guarded_path`] with its three mounted shapes named in
//!    [`PUBLIC_ROUTES`], so a future sibling route there is private by default instead of anonymous.
//! 3. Template matching is **segment-exact** ([`matches_template`]), never `starts_with`, so a new
//!    route that merely shares a prefix with an allowlisted one
//!    (`/api/public/bookings/public/slots/available/:tenant_id` does NOT cover its own
//!    `/api/public/bookings/public/slots/available`, which is private) is private until it is
//!    written down here. **One exception, written as a trailing `*name`**: `/api/agent/*rest`, the
//!    forwarding agent door, which is one route by design and needs one entry. Every other template
//!    keeps the segment-exact rule, including `/api/agentX/...` — a bare prefix is still not a match.
//!
//! The one NAMED GAP this census found — `/api/telnyx/{webhook,sms-webhook}` verified neither a
//! signature nor a shared key, so an anonymous POST was answered `{"status":"ack"}` — is now CLOSED
//! (kanban t_fd5000e1). Both receivers verify Telnyx's Ed25519 `telnyx-signature-ed25519` over
//! `<telnyx-timestamp>|<raw body>` against the deployment's `TELNYX_PUBLIC_KEY`, enforce a freshness
//! window, and refuse a replay: 401 for a delivery that fails the check, 503 when this deployment has
//! no key configured at all. They remain on [`PUBLIC_ROUTES`] because a webhook receiver cannot
//! present a JWT — the signature is the credential, checked in the handler before anything is read
//! or written, which is what closes the gap without breaking inbound SMS/voice.
//!
//! The SECOND anonymous receiver that census named — `POST /api/v1/webhooks/mailgun/inbound` — was
//! a method-blind [`PUBLIC_ROUTES`] entry whose only gate (a per-domain Mailgun signing key) was
//! OPTIONAL: a domain with no key configured fell through the handler's reconstruction branch and
//! the delivery was processed anyway, so an anonymous caller could name a mailbox on it and create
//! contacts/tickets/events in that tenant (reproduced live 2026-10-11: HTTP 200 with one row in
//! each of the three tables). It is CLOSED (kanban t_7f134e77) in the same shape as Telnyx above:
//! the entry stays — Mailgun presents no session and cannot carry the shared key — and the
//! per-domain signing key is now MANDATORY. A delivery that does not validate, including one for a
//! domain that has no signing key configured at all, is answered 401 before any read of the body is
//! turned into a write. The unguessable-address variant was rejected: Mailgun is handed one fixed
//! route URL for every tenant, so it would mean re-provisioning each domain's route, and the
//! signing key is the credential Mailgun can actually carry.
//!
//!   +2 mounts (2026-11-18, kanban t_3f4c16a7), HOW A CUSTOMER PAYS: `GET|PUT
//!        /api/admin/billing-settings` (the operator's own payment details, on the platform-admin
//!        router — private by default, measured anonymous 401 and refused for a tenant owner by the
//!        router's platform-admin gate) and the ANONYMOUS price list `GET /api/v1/public/plans`,
//!        which the marketing pricing page reads with no session and therefore joins
//!        [`PUBLIC_ROUTES`] — the one deliberate anonymous entry this card adds. Both were measured
//!        live after the deploy. The extractor now resolves 474 mounted `.route(..)` calls / 462 on
//!        /api** (474 = 462 /api + the 12 root-level mounts), and those are what
//!        `the_census_shape_is_what_the_docs_say` pins.
//!
//!   +6 mounts (2026-12-15, kanban t_f8e502b0), the per-account LEGAL LIBRARY: 4 console routes
//!        under `/api/legal-library` (documents list/get/put, item resolved, override put/delete),
//!        the anonymous public read `GET /api/public/legal/resolve/:doc_key` (PUBLIC_ROUTES), and
//!        the ONE shared page per document kind `GET /legal/:doc_key` (a root-level mount; no
//!        page per campaign or per reward). 795 mounted routes / 772 on /api** (795 = 772 + 23
//!        root-level mounts), which is what the census test pins.
//!
//!   +5 mounts (2026-12-16, kanban t_0db3e0ed), the per-account MEDIA LIBRARY: 4 console paths
//!        under `/api/media-library` (assets list/upload, asset get/rename/delete, asset content
//!        get/replace, asset use) and the anonymous published read `GET /api/public/media/:id`
//!        (PUBLIC_ROUTES). The router itself now counts 803 mounted routes / 780 on /api**
//!        (803 = 780 + 23 root-level mounts), which is what the census test pins.
//!
//!   +1 mount (2026-12-16, kanban t_432a046b), MEDIA ISOLATION: `GET
//!        /api/media-library/assets/:id/signed-url` — a signed R2 GET for an asset the caller owns
//!        (another account's id is 404, never a link). The router now counts 804 mounted routes /
//!        781 on /api** (804 = 781 + 23 root-level mounts).
//!
//!   +4 mounts (2026-12-16, kanban t_645cef1c), PUSH NOTIFICATIONS server half:
//!        `/api/notifications/devices` (GET list + POST register), `DELETE /api/notifications/devices`
//!        (and `POST /api/notifications/devices/unregister`) and
//!        `GET|PUT /api/notifications/preferences`. Session-only (no PUBLIC / API_KEY / INTERNAL
//!        entry); the caller's own tenant and user come from the session claims. The router itself
//!        now counts 808 mounted routes / 785 on /api** (808 = 785 + 23 root-level mounts), which
//!        is what the census test pins.
//!
//!   +2 mounts (2026-12-30, kanban t_c794675f), PUBLIC GALLERY AND CHECKOUT (Card 14): the item
//!        page's ONE request form `POST /api/public/products/:slug/request` (PUBLIC_ROUTES: "Book
//!        now" / "Request a quote" create the contact, the deal and the draft quote; an internal
//!        item is 404) and the account's own address `GET /shop` (a root-level mount: the account
//!        comes from the Host header, not the URL). Neither adds a guarded arm. The router now
//!        counts 1004 mounted routes / 968 on /api** (1004 = 968 + 36 root-level mounts), which
//!        is what the census test pins.
//!
//! # Credentials accepted
//!
//! * **App JWT** — `Authorization: Bearer <jwt>`, HS256 over `JWT_SECRET`, `iss=coreswift`,
//!   `aud=coreswift-api` (the same `auth::middleware::verify_token` every handler uses). This is
//!   the only credential the boundary *verifies*.
//! * **`X-Internal-Key`** — the app's own `INTERNAL_SYNC_KEY`, for [`INTERNAL_ROUTES`] only,
//!   compared constant-time, and never accepted when the app has no key configured.
//! * **Issued personal API key** — `Authorization: Bearer *** for [`API_KEY_ROUTES`] only. The
//!   key is opaque and its validation is a database read the handler already performs
//!   (`external_api::resolve_key` against `personal_api_keys`), so the boundary requires only that
//!   a non-empty bearer be present — plus ONE property of the key itself: a `read_only` key
//!   (migration 210) is refused with **403** on every method/path not in
//!   [`READ_ONLY_KEY_ROUTES`]. That is the REST half of a role the MCP door already enforced, and
//!   it is an explicit allowlist: a route added later is refused until it is listed (kanban
//!   t_ce51cf34).
//! * **Either of the two, on a DUAL door** — [`DUAL_CREDENTIAL_ROUTES`] accepts the shared
//!   `x-internal-key` OR an issued API key (kanban t_7006ae48). A peer that has not migrated keeps
//!   the shared arm byte-for-byte; a BYOK workspace presents its own key, and the handler resolves
//!   the workspace FROM THE KEY and refuses a body that names another one.
//!
//! Otherwise the boundary never *widens* a caller's reach: it decides nothing about tenancy or
//! which tenant a request may touch. It can refuse a caller that presents no credential at all, and
//! it can refuse a credential whose own `api_role` says "read only" on a write.
//!
//! # Adding a route
//!
//! Leave it out of all three lists and it is private. Add an entry only when the route must answer
//! a caller that presents no credential — and add the shape to the test module below, so the
//! decision and its reason are recorded with the code.

/// Routes that may be reached with NO credential at all.
///
/// Templates use axum's `:param` spelling and match by segment (see [`matches_template`]), so
/// `/api/webhook/:token/:action` accepts `/api/webhook/abc/create` but never
/// `/api/webhook/abc/create/extra`.
pub const PUBLIC_ROUTES: &[&str] = &[
    // --- liveness ----------------------------------------------------------------------------
    // Read by the fleet uptime watchdog, by this app's deploy script (which fails the deploy on
    // anything but 200) and by nginx. `/api/admin/health` is the operator's own probe — the
    // admin router mounts it on an explicit `public` sub-router ("except health check") and it
    // returns service+database status only, never tenant data.
    "/api/health",
    "/api/ready",
    "/api/admin/health",
    // --- account entry points -----------------------------------------------------------------
    // Signup/login/refresh/recovery: this is where a credential is created, so they are anonymous
    // by definition. Each carries its own rate-limit bucket (auth / password) mounted inside
    // `auth::router`, which is where the abuse control lives.
    "/api/auth/register",
    "/api/auth/login",
    // The web server's own question, asked before it serves a static guide: "is this request carrying a
    // live session?" It must answer anonymously (that is the point - the answer itself is the check), and
    // it reveals nothing beyond valid-or-not.
    "/api/auth/session/check",
    "/api/auth/refresh",
    "/api/auth/forgot-password",
    "/api/auth/reset-password",
    // The SECOND arm of the sign-in address change (kanban t_bd31809e). The customer opens the mailed
    // link in a browser and has NO session — the token in the query string IS the credential the
    // message just delivered, exactly like the reset link above. It writes nothing but that token's
    // own row (`users.email` of the user the token names, once). Its authenticated twin
    // (`POST /api/auth/email-change`) is deliberately NOT here: asking to move an address is an act on
    // the caller's own account and stays behind the session.
    "/api/auth/email-change/confirm",
    // THE FLEET-STANDARD PREFIX — the same anonymous doors again (David, 2026-11-26). `main.rs`
    // mounts the ONE auth router a second time at `/api/v1/auth`, so this app answers the path
    // every sibling app serves. Only the arms that are anonymous on the `/api/auth` tree are
    // repeated: signup, the credential, the refresh, the two recovery mails and the mailed
    // address-change confirmation. `/api/auth/logout` is deliberately absent on BOTH prefixes even
    // though the handler sits on the router's public group — it needs the caller's own token to
    // blacklist it, and the boundary answers 401 to a stranger on either path. The GUARDED half
    // (`/me`, `/invites`, `/invite`, `/team/*`, `/initial-password`, `/email-change`,
    // `/close-account`, `/erase-data`) is private by default on both prefixes and joins no
    // allowlist at either.
    "/api/v1/auth/register",
    "/api/v1/auth/login",
    "/api/v1/auth/refresh",
    "/api/v1/auth/forgot-password",
    "/api/v1/auth/reset-password",
    "/api/v1/auth/email-change/confirm",
    // --- public catalogues ---------------------------------------------------------------------
    // The signup wizard populates its provider and industry pickers from these before a session
    // exists. Both read platform-level rows with no tenant column (`provider_keys` mounts
    // `/available-providers` on an explicit `public` sub-router; `industries` mounts `/available`
    // the same way).
    "/api/available-providers",
    "/api/industries/available",
    // INDUSTRY PACKS (kanban t_57952d51): the signup page's "What kind of business is this?" picker
    // reads the pack catalogue before a session exists. Catalogue only (codes, names, versions,
    // counts); no customer data.
    "/api/industry-packs/catalog",
    // The ANONYMOUS PRICE LIST (kanban t_3f4c16a7). The marketing pricing page at
    // `nginx/www/coreswift/pricing.html` is read by a visitor with no session, and it carries the
    // operator's own `payment_instructions` ("how do I pay you?") beside the tiers — this app has no
    // card till at all, so those words are the only way money reaches the business. Narrow by
    // construction: active plans' slug/name/amounts/allowances and the operator's words, no ids, no
    // `checkout_url`, no raw feature JSON. Measured anonymous: 200.
    "/api/v1/public/plans",
    // --- public booking surfaces (a visitor has no session) -------------------------------------
    // The public booking page resolves a tenant by id and lists that tenant's open slots, and a
    // visitor books without an account. All three are scoped to the tenant named in the path/body
    // by the handler.
    "/api/public/bookings/public/checkout",
    "/api/public/bookings/public/slots/available/:tenant_id",
    "/api/public/bookings/public/slots/questions",
    // The HOSTED CALENDAR ADDRESS (kanban t_8457bfef). A visitor reaches `<workspace>.coreswiftcrm.com`
    // (or the workspace's own domain) with no session at all — that address IS the capability for
    // "show me this workspace's public calendar". Neither arm accepts a workspace id from the caller:
    // both resolve it from the request's `Host` header, so `GET` reads only calendars that are active
    // and `POST` writes a booking into the workspace the Host named.
    "/api/public/calendar/site",
    "/api/public/calendar/site/:slug",
    "/api/public/calendar/book",
    // --- THE CLIENT PORTAL (kanban t_adec685a) -------------------------------------------------
    // A client of the business has no console session and never will: their credential is a stateless
    // HMAC grant in the `x-portal-token` HEADER, minted from an emailed one-time link, and every arm
    // below resolves the ACCOUNT from the request's `Host` (portal.<customer-domain>, a row in
    // `portal_hosts`) and filters every statement by that account plus the grant's address. Nothing
    // here reads a tenant id from the caller, so these doors cannot be aimed at another business.
    //
    // They are anonymous at the BOUNDARY only in the same sense the support portal's JSON is: the
    // boundary cannot see the header credential, so the handler decides — and refuses with 401.
    "/api/portal/link",
    "/api/portal/link/consume",
    "/api/portal/me",
    "/api/portal/deals",
    "/api/portal/messages",
    "/api/portal/messages/:id",
    "/api/portal/messages/:id/reply",
    "/api/portal/files",
    "/api/portal/files/sign",
    "/api/portal/files/:id/complete",
    "/api/portal/files/:id/download",
    "/api/portal/files/:id",
    // The TEAM's side (`/api/portal-admin/**`) is deliberately NOT here: it is a console surface, it
    // carries the session, and it must answer 401 to a stranger exactly like every sibling module.
    // Public contact form on the marketing site.
    "/api/public/contact",
    // The served contact page's filing arm (2026-11-06). Every support address this app printed lived
    // on a domain publishing MX = 0, so a locked-out customer's message bounced and they stayed locked
    // out. No credential, no workspace: ONE ticket with a NULL tenant, the address the visitor typed,
    // at most three per address per hour. A platform admin's queue labels it "Website visitor".
    "/api/public/support-request",
    // The PLAN-REQUEST twin of the arm above (2026-11-30). A visitor on the $1 Inbox page is not
    // signed in, and what they are doing is asking for a PLAN — filed through the support form, the
    // row was a generic ticket with the plan only in prose, so the operator's plan-request queue
    // could not count demand for a plan that is not on sale yet. This door writes
    // `source = 'plan_request'` + `plan_slug`, the same row shape the signed-in door writes. Same
    // guards as the form: real address, a REALLY priced plan, three an hour, idempotent.
    "/api/public/plan-request",
    // The READ twin of the arm above (2026-11-07): the visitor who filed that message cannot sign
    // in — that is why they used the page — so the operator's answer, which lives in
    // `ticket_messages`, was unreachable to them. The reference (the ticket's own uuid) plus the
    // address they filed with is the capability; every mismatch answers one neutral sentence.
    "/api/public/support-answer",
    // THE CANONICAL EVENT INBOX, public doors (kanban t_cf475ea4). A customer's own site has no
    // session: the workspace token in the query string names the workspace and can only WRITE an
    // event into it (never read one). The snippet file is fetched by a browser as a script.
    "/api/public/sequence-events/snippet",
    "/api/public/sequence-events/snippet.js",
    "/api/public/sequence-events/native",
    // THE PERSONAL REFERRAL LINK (kanban t_7b2f3629): `/api/public/referral/<code>` is the read
    // (who sent you) + the write (leave your details). The code in the link IS the credential; it
    // can only ever write a referral for the workspace that owns it, and a self-referral earns
    // nothing. Its page `/r/<code>` is a ROOT-level mount outside the /api boundary (the same shape
    // as `/legal/:doc_key`), so it is served without the boundary middleware and is not listed here.
    "/api/public/referral/:code",
    // The per-tenant email-branding logo (kanban t_feab8aff). A MAIL CLIENT fetches this <img src>
    // with NO credential at all — a token-gated logo would simply never render. It returns one
    // thing: the image that tenant uploaded, keyed by an unguessable uuid; 404 when there is none.
    // The authenticated twin (`POST|DELETE /api/account/branding/logo`) stays private.
    "/api/branding/logo/:tenant_id",
    // The signed-in user's own profile PICTURE (kanban t_87b857f8). Same shape and same reason as
    // the branding logo directly above: an `<img src>` fetches this with no credential, and it
    // returns one thing — the picture that user uploaded, keyed by the unguessable user uuid; 404
    // when there is none. The authenticated twin (`POST /api/profile/avatar`) stays private.
    "/api/avatars/:user_id",
    // --- receivers whose own credential travels in the path -------------------------------------
    // `/api/webhook/{token}/{action}`: the token IS the credential — `webhook::handlers` looks the
    // automation webhook up by `webhook_token` and answers 401 for an unknown one ("No auth header
    // needed — the token identifies the tenant"). n8n and Hermes post here.
    "/api/webhook/:token/:action",
    // (The Unified Inbox receiver that used to sit here is now in INTERNAL_ROUTES below — it WRITES
    // a `cs_messages` row, so it is not an anonymous surface; kanban t_36cf12d0.)
    // Mailgun's inbound-parse receiver. Mailgun cannot present a JWT or the shared key, so the
    // credential lives in the handler: the per-domain Mailgun signing key, HMAC-SHA256-verified
    // over (timestamp + token) by `providers::mailgun::accept_inbound`. A delivery that does not
    // validate is REFUSED — including one for a domain with no signing key configured at all, which
    // used to be processed anyway and made such a domain an anonymous writer of contacts/tickets/
    // events (kanban t_7f134e77, reproduced live 2026-10-11).
    "/api/v1/webhooks/mailgun/inbound",
    // The same receiver at the OTHER shape customers copy from the events webhook (measured 2026-11-20:
    // a customer posted here and got 401 because nothing was mounted). Same handler, same authentication.
    "/api/webhooks/mailgun/inbound",
    // SendGrid's Inbound Parse receiver (kanban t_04db9228). SendGrid signs nothing — its inbound
    // parse has no HMAC and no shared-secret header — so the credential is the per-domain token in
    // the path: the handler resolves the domain BY that token (unique index) and refuses an unknown
    // one before a field is read. Same shape as `/api/webhook/:token/:action` above, where the token
    // identifies the tenant. It must stay anonymous because SendGrid presents no session and cannot
    // carry our internal key.
    "/api/v1/webhooks/sendgrid/inbound/:token",
    // --- provider push receivers (their own channel/signature is the credential) -----------------
    // Google Calendar push: the channel id and resource id are the credential, checked by the
    // handler (measured live: an anonymous post is answered 400 "Missing X-Goog-Channel-ID").
    "/api/google-calendar/webhook",
    // The OAuth redirect target Google sends the browser back to — there is no session yet.
    "/api/google-calendar/oauth-callback",
    // Telnyx call/SMS event receivers. Their credential is the delivery's own Ed25519 signature,
    // verified in the handler (`telnyx::verify`) before the event is read: `telnyx-signature-ed25519`
    // over `<telnyx-timestamp>|<raw body>` against the deployment's `TELNYX_PUBLIC_KEY`, plus a
    // freshness window and a replay guard — a delivery that fails is answered 401 (503 when no key is
    // configured here), so nothing unsigned is applied (kanban t_fd5000e1). Measured live 2026-10-06:
    // before, an anonymous `POST {}` reached the handler and was answered `{"status":"ack"}`; after,
    // the same POST is refused before any read. They cannot present a JWT, which is exactly why the
    // check lives in the handler and the entries stay here.
    "/api/telnyx/webhook",
    "/api/telnyx/sms-webhook",
    // --- the public widget surface is deliberately NOT here ---------------------------------------
    // It is a SERVED surface: `GET /s/:tenant_slug/widgets/:widget_slug/embed.js` and
    // `POST /s/:tenant_slug/widgets/:widget_slug/submit`, merged at the ROOT of the router by
    // main.rs (`support_widgets::public_router`), because that is the URL `POST /api/widgets`
    // advertises to the operator and the one BOTH nginx vhosts already proxy (`location /s/` in
    // sites/coreswift.conf — the same family as `/s/:tenant_id/widget.js` and the 💬 My Support
    // portal). `is_guarded_path` covers `/api/**` and `/inbound/**` only, so it is outside this
    // boundary by construction and needs no entry, exactly like those.
    // The two entries that used to sit here were the DOUBLED `/api/widgets/widgets/...` spelling of
    // arms mounted inside the router main.rs nests at `/api/widgets`: the nest prefix was the bug
    // (kanban t_f6bb2958). The advertised `/s/...` URL 404'd while a non-canonical doubled path
    // answered 200. Both entries and both mounts are gone — do NOT "fix" that by allowlisting the
    // single-prefix `/api/widgets/<tenant>/<widget>/submit` instead: a caller that guesses it is
    // refused 401 here, like any other unnamed /api path, and that is the intended answer.
    // --- inbound machine receivers (credential = the key prefix in the path) ---------------------
    // `inbound::router` is mounted at the root and authenticates by the key prefix in the URL
    // ("No auth middleware — authentication is via key_prefix in URL"; v1 additionally checks the
    // `x-satellite-key` header). Named here so a NEW route under `/inbound/` is private by default.
    "/inbound/:key_prefix/:event_type",
    "/inbound/v2/:key_prefix/:event_type",
    // --- booking engine, buyer-facing ----------------------------------------------------------
    // A buyer has no account here: the public booking pages are how a stranger reserves a slot and
    // pays. Six paths, nothing else — every admin route of the engine stays private by default.
    // The engine's own hold/expiry rules are what stop two buyers taking the same slot, so this
    // being anonymous cannot oversell anything.
    // what a customer may read of the knowledge base, for the account their widget names
    "/api/public/helpdesk/kb",
    // a stranger browsing the help centre: its menu, one article, and one vote
    "/api/public/helpdesk/kb/index",
    "/api/public/helpdesk/kb/article",
    "/api/public/helpdesk/kb/vote",
    "/api/public/booking/c/:slug",
    "/api/public/booking/c/:slug/availability",
    // WHAT THE PAGE IS SHOWING AND WHY (2026-11-23): the line that tells a visitor more dates open as
    // the calendar advances. Public because the page it describes is public.
    "/api/public/booking/c/:slug/limits",
    "/api/public/booking/c/:slug/form",
    "/api/public/booking/c/:slug/quote",
    // THE PRICE CALCULATOR (kanban t_e5e36ed6): the questions the calendar's pricing mode asks,
    // and the price the server computes for the answers. Read-only arithmetic on the owner's own
    // published pricing — it writes nothing and reaches no customer's row.
    "/api/public/booking/c/:slug/calculator",
    "/api/public/booking/c/:slug/orders",
    // THE BOOKING PAGE'S CORE-SWIFT ACCOUNT DOORS (kanban t_dc73741d): sign in with an existing
    // account, create a free one right there, and read back who the page's own booking-scoped
    // credential names. Anonymous by necessity — the visitor has no console session yet — and each
    // door is guarded exactly like its console twin: the shared attempt-guard sign-in check / the
    // ONE signup writer (operator signup switch, named workspace, one-email-one-account, no
    // password, emailed set-password link), the auth rate-limit bucket and the body deadline. What
    // they answer is a `scope = "booking"` credential that no console route accepts.
    "/api/public/booking/account/signin",
    "/api/public/booking/account/signup",
    "/api/public/booking/account/session",
    // A PAYMENT PROVIDER REPORTS A COMPLETED SALE (2026-11-25). Anonymous because a provider holds no
    // session; the lock is the calendar's own key in `x-booking-payment-key`, checked in
    // `booking::handlers::public_payment_notice`, which also refuses a wrong amount or an unknown
    // reference. Declared here so the door is measurable rather than an accident of the path.
    "/api/public/booking/payments/:provider",
    // The booking DEPOSIT (kanban t_d1a19cf8): a buyer holding the order id asks for a card page on the
    // workspace's own processor. Public by the same rule as the order read beside it — the buyer has no
    // account — and the row itself decides whether a charge already exists.
    "/api/public/booking/orders/:id/deposit",
    // The manage link a confirmation carries. The 64-character token IS the credential, so these
    // are anonymous by design and scoped to one order - a caller cannot reach anyone else's.
    // the root of a booking address: where to send a visitor who opened it with no calendar
    "/api/public/booking/host",
    // the powered-by badge for that booking page (ARCHITECTURE 4.18). Public for the same reason as
    // the page itself: it is two derived lines and a link, read by a visitor holding no session.
    "/api/public/booking/badge",
    "/api/public/booking/manage/:token",
    "/api/public/booking/manage/:token/cancel",
    "/api/public/booking/manage/:token/reschedule",
    "/api/public/booking/manage/:token/rebook",
    // CARD 19 — THE SPONSOR'S PRIVATE AD PAGE AND ITS UPLOAD (kanban t_1064fdee). Anonymous BY
    // NECESSITY: a sponsor who has just paid holds no session, and the long random code in the path
    // is the whole credential. It opens ONE order — never a list, never another booking — and shows
    // no prices; the upload arm accepts only pictures, PDF and text, sniffed by their bytes.
    "/api/public/booking/ad/:token",
    "/api/public/booking/ad/:token/upload",
    // CARD 19 — the sponsor approves the design our team made on their own private page, and a
    // mail provider hands us a sponsor's reply on the calendar's own inbound key (the key in the
    // path IS the credential: one calendar only, unguessable, and it only ever writes that
    // calendar's booking).
    "/api/public/booking/ad/:token/decision",
    "/api/public/booking/ad-reply/:key",
    // CARD 19 REMAINDER (kanban t_506b5608): the waiting list a visitor joins when every time is
    // full; the opaque signed reference a booking link hands the page to prefill a name and an
    // email (signed, names no PII, answers only those two fields); and the private crew link,
    // where the link token rides the URL fragment, a 6-digit code is texted to the phone on file,
    // and the session travels in the x-crew-session header.
    "/api/public/booking/c/:slug/waiting-list",
    "/api/public/booking/ref/:ref",
    "/api/public/booking/crew/code",
    "/api/public/booking/crew/verify",
    "/api/public/booking/crew/me",
    "/api/public/booking/crew/me/jobs/:id/state",
    "/api/public/booking/crew/me/jobs/:id/photos",
    "/api/public/booking/crew/me/jobs/:id/photos/:photo_id",
    "/inbound/v3/:key_prefix/:event_type",
    // The opt-out itself (2026-11-19). Anonymous BY NECESSITY and the token in the path is the whole
    // credential: the person clicking it has no session, and the mailbox provider's one-click arm
    // (RFC 8058 `List-Unsubscribe-Post`) posts here with no human at all. It reads one signed token
    // (account + address + mail class) and writes one suppression row for THAT account — it can
    // neither read nor name another tenant's data, and it cannot lift a suppression.
    "/api/public/unsubscribe/:token",
    // THE PUBLIC NEWSLETTER SUBSCRIBE DOOR (kanban t_b6748c6a): the per-list hosted page under
    // `/s/subscribe/:token` (root level, not guarded) and its three JSON arms here. Anonymous by
    // necessity — a city reader has no session — and the token in the path is the credential: it
    // resolves ONE row of `newsletter_public_lists` (workspace + existing "<City> - Subscribers"
    // list + existing city newsletter tag). The subscribe arm answers 422 for a malformed email,
    // 409 for a suppressed/unsubscribed address, 429 past its own per-IP bucket, and is idempotent.
    "/api/public/newsletter/:token",
    "/api/public/newsletter/:token/subscribe",
    // The per-list opt-out lookup (kanban t_a332b4b2): carries the same public token as the
    // subscribe door and answers which city newsletters ONE email address is on, so the page can
    // show a checkbox per list. Anonymous for the same reason — the reader has no session — and
    // rate-limited by `newsletter_rate_limit_middleware` like its sibling arms.
    "/api/public/newsletter/:token/subscriptions",
    "/api/public/newsletter/:token/unsubscribe",
    // THE CUSTOMER'S QUOTE DOOR (kanban t_6adfc57b, Card 4): the quote page at `/q/:code` (root
    // level, not guarded) and its JSON arms here. Anonymous by necessity — a customer opening a
    // quote on their phone has no session — and the 64-hex random code in the path is the ONLY
    // credential: it resolves ONE quote root and never reveals another quote.
    "/api/public/quotes/:code",
    "/api/public/quotes/:code/accept",
    "/api/public/quotes/:code/decline",
    "/api/public/quotes/:code/question",
    "/api/public/quotes/:code/pdf",
    // E-SIGNATURES (kanban t_f606caf8, Card 5): the signer's anonymous door — the 64-hex code in
    // the path IS the credential and answers ONE signature request.
    "/api/public/esign/:code",
    "/api/public/esign/:code/sign",
    "/api/public/esign/:code/decline",
    "/api/public/esign/:code/pdf",
    // INVOICES AND PAYMENT LINKS (kanban t_b921e0e6, Card 6): the customer's invoice door at
    // `/i/:code` (root level) and the payment link checkout at `/buy/:code` (root level), with their
    // JSON arms here. Anonymous by necessity — a customer paying on their phone has no session — and
    // the 64-hex code in the path is the credential: it answers ONE invoice or ONE link of ONE
    // workspace. The NMI return hop carries the payment id, completes the tokenized sale and
    // redirects back; the signed receiver is what confirms the money.
    // PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the public item read by its unguessable
    // slug (public or private-by-slug; an internal item answers 404).
    "/api/public/products/:slug",
    // The item page's ONE request form (kanban t_c794675f, Card 14): "Book now" / "Request a
    // quote" create the contact, the deal and the draft quote. Public by the same unguessable
    // slug; an internal item answers 404 here too.
    "/api/public/products/:slug/request",
    // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the customer's own
    // subscription page arms. The unguessable portal token in the path is the credential and
    // answers ONE subscription of ONE workspace; the tenant always comes from the row.
    // THE SUBCONTRACTOR'S PORTAL (kanban t_e5e36ed6): the token in the path is the credential and
    // names ONE job and ONE subcontractor for fourteen days. Public by design: a subcontractor is
    // not a CoreSwift user and never signs in. Nothing here lists jobs, names an account or takes an
    // id — every answer and every move comes from the token itself.
    "/api/public/dispatch/portal",
    "/api/public/dispatch/portal/accept",
    "/api/public/dispatch/portal/en-route",
    "/api/public/dispatch/portal/start",
    "/api/public/dispatch/portal/proof",
    "/api/public/dispatch/portal/checklist",
    "/api/public/dispatch/portal/complete",
    // THE CUSTOMER'S SIGN-OFF (kanban t_e5e36ed6): the work being asked about and the customer's
    // answer. Public by design — a customer has no account — and the token rides the header, never
    // the URL, so it cannot land in an access log. Nothing here lists jobs.
    "/api/public/dispatch/signoff",
    "/api/public/subscriptions/:token",
    "/api/public/subscriptions/:token/cancel-offer",
    "/api/public/subscriptions/:token/cancel",
    "/api/public/subscriptions/:token/pause",
    "/api/public/subscriptions/:token/resume",
    "/api/public/subscriptions/:token/change-plan",
    "/api/public/subscriptions/:token/update-card",
    "/api/public/subscriptions/:token/monthly-reminders",
    "/api/public/invoices/:code",
    "/api/public/invoices/:code/pay",
    // The one-click upsell's two buttons on the PAID invoice page (kanban t_2cfbb71f, Card 6C):
    // accept charges the card the processor kept; decline records the no. The 64-hex code is the
    // credential, exactly like the invoice's own arms above.
    "/api/public/invoices/:code/upsell/:offer_id/accept",
    "/api/public/invoices/:code/upsell/:offer_id/decline",
    "/api/public/pay-links/:code",
    // The discount code a buyer types on the checkout: priced by the server, nothing spent here
    // (kanban t_c90937c7, Card 6B).
    "/api/public/pay-links/:code/coupon",
    "/api/public/pay-links/:code/start",
    // THE AFFILIATE'S OWN STATEMENT (kanban t_7ed58583, Card 6E): the unguessable portal token in
    // the path is the credential and answers ONE affiliate's statement of ONE workspace. The
    // tracked link `/a/<code>` and the statement page `/affiliate/<token>` are root-level pages.
    "/api/public/affiliates/:token",
    // DIGITAL DELIVERY (kanban t_134285b1, Card 6F): the per-purchase code in the path is the
    // credential — the receipt + downloads as JSON and the "Resend my receipt" arm. The pages
    // `/d/<code>` and `/d/<code>/f/<file id>` are root-level; the second carries an expiring
    // signature keyed by that purchase's own code.
    "/api/public/deliveries/:code",
    "/api/public/deliveries/:code/resend",
    // "Lost your receipt?" on the checkout page: the buyer types the email they paid with; the
    // answer is the same sentence whether or not a paid purchase matched.
    "/api/public/pay-links/:code/resend-receipt",
    "/api/payment-webhooks/invoice-return",
    // The provider's event stream (delivered / bounced / complained / dropped). Anonymous because a
    // provider has no session; the HMAC signature over timestamp+token is the credential, verified
    // before a row is written. It attributes an event only to the account this app itself logged as
    // the sender of the message the event names — a body cannot choose a tenant.
    //
    // BOTH of these were first appended to `API_KEY_ROUTES` by mistake, which is why they answered
    // 401 "Authentication required" live: a route on the wrong list is anonymous in the docs and
    // private in production, and no unit test can tell the two apart. `anonymous_arms_are_on_the
    // _public_list` below pins the CLASS, not these two paths.
    "/api/webhooks/mailgun/events",
    // THE THREE PAYMENT RECEIVERS (kanban t_4241f51d). Anonymous by necessity: Stripe, NMI and
    // Electronic Payments (Merchant360) cannot hold a session. Each is authenticated by the provider's
    // OWN signature over the raw body — Stripe/EPI `t=<unix>,v1=<hex>`, NMI `t=<nonce>,s=<hex>` — and
    // each refuses an unsigned, forged, stale or replayed delivery with a 4xx before parsing it. Since
    // t_d1a19cf8 a VERIFIED, newly-recorded event also applies the payment it names (seats the plan /
    // marks a booking deposit paid) — never from the body alone: the tenant is whoever's signing secret
    // verified it, and every write is guarded on a pending row.
    "/api/payment-webhooks/stripe",
    "/api/payment-webhooks/nmi",
    "/api/payment-webhooks/epi",
    // NMI's Three-Step Redirect returns the BUYER'S BROWSER here with the token it issued (kanban
    // t_d1a19cf8). Public because a browser carries no session after a redirect; it completes the sale
    // on our side and answers the buyer with a 200 screen of its own (kanban t_67cbda87). It cannot
    // seat a plan — NMI's signed receiver above is the only confirmation — so replaying this URL
    // changes no entitlement.
    "/api/payment-webhooks/checkout-return",
    // THE PAYPAL RAIL (kanban t_e6df4cc5, David 2026-12-11). PayPal shares no HMAC secret, so its
    // receiver asks PAYPAL (`verify-webhook-signature`) whether the transmission is genuine before
    // anything is recorded — an unverifiable delivery is refused. The `paypal-return` hop is the
    // buyer's browser coming back with the approved order: it CAPTURES the money server-side and
    // never seats a plan (the verified receiver above does that), so a replay grants nothing.
    "/api/payment-webhooks/paypal",
    "/api/payment-webhooks/paypal-return",
    // THE GROWTH SURFACES (kanban t_95b5125d): a prospect fills the qualification form, and a client
    // opens the report link their agency shared. Neither carries a session; the form resolves its
    // workspace FROM THE FORM ROW (never from the caller) and the report resolves it from an
    // unguessable token. Both are POST/GET only and neither can name another tenant.
    // MILESTONE PAGES (audit gap 12.8): choose what you get, rate our help, keep me on the list, and
    // the hop to the review page. The signed link names one person (or one ticket) in one account,
    // the page runs in that account's scope, and opening it changes nothing.
    "/api/public/milestones/preferences/:token",
    "/api/public/milestones/rate/:token",
    "/api/public/milestones/keep/:token",
    "/api/public/milestones/go/:token",
    "/api/public/growth/prequal/:slug",
    "/api/public/growth/report/:token",
    // THE LEGAL LIBRARY's public read (fleet standard, 2026-12-15): resolves the PUBLISHED legal
    // text for one public form slug or campaign id. It never returns an unpublished document and
    // never another account's draft; the form row / campaign row supplies the workspace.
    "/api/public/legal/resolve/:doc_key",
    "/api/public/legal/surface/:surface",
    // THE MEDIA LIBRARY's anonymous read (kanban t_0db3e0ed): serves a PUBLISHED account image
    // by its unguessable id. An unpublished draft (or an unknown id) answers 404 for everyone.
    "/api/public/media/:id",
    // THE AFFILIATE PROVISIONING RECEIVER (kanban t_080ad5a1). Anonymous at the boundary by
    // necessity — the caller is a sibling app with no session — and its credential is the
    // HMAC-SHA256 over `timestamp.body` in `X-Signature`, verified in the handler BEFORE the
    // body is parsed, with a 300 s replay window and a constant-time compare. It refuses every
    // call (503) while `AFFILIATE_HMAC_SECRET` is unset, so naming it here grants no access by
    // itself. Declared so the door is measurable rather than an accident of the path.
    "/api/internal/provision",
    "/api/internal/consent-credential",
    // CARD 21 — THE CALENDAR ADD-ON's public booking widget (coreswift-calendar-options): a visitor
    // with no account opens a PUBLISHED calendar and books. The calendar id is in the path and the
    // crate's own host gate refuses an unpublished/unknown one before any handler reads a row; the
    // three arms are the setup read, the availability read and the booking write.
    "/api/public/calendar-options/booking/:cal/setup",
    "/api/public/calendar-options/booking/:cal/availability",
    "/api/public/calendar-options/booking/:cal/book",
    // The iCal feed: the token in the path IS the credential (24 random bytes from the OS CSPRNG,
    // stored only as a SHA-256 hash, revocable). An unknown or revoked token answers 404.
    "/api/ical/:token",
];

/// Service-to-service routes: reachable with the app's own shared key and nothing else.
///
/// These are the mounts whose handlers each check `x-internal-key` against `INTERNAL_SYNC_KEY`,
/// previously reached through `auth_middleware`'s blanket `/internal/` bypass. The key is now
/// demanded at the boundary *in addition to* the handler's own check, so a route added under one of
/// these prefixes without an entry here is refused as an ordinary private route instead of being
/// anonymous until its author remembers.
pub const INTERNAL_ROUTES: &[&str] = &[
    // Cross-app sync from the satellite apps (ADASwift, FunnelSwift, WorkflowSwift, ...).
    "/api/internal/contacts",
    "/api/internal/lists",
    "/api/internal/lists/:list_id/members",
    "/api/internal/tenants/lookup",
    // The DEPROVISION door (kanban t_c88f907f): a sibling fleet app takes back the workspace it
    // was provisioned (`multi-directory`'s delete door). `DELETE`, same shared key, and the
    // handler additionally requires the workspace's own slug as confirmation and refuses any
    // workspace that is not a machine-provisioned mirror (`tenant_purge`).
    "/api/internal/tenants/:id",
    "/api/internal/tags",
    "/api/internal/tags/assign",
    "/api/internal/tags/delete",
    "/api/internal/tags/list",
    // The currency rate table's daily refresh (kanban t_44c1aaa4): the fleet's n8n cron posts
    // here, and the handler verifies the same shared key. Named so the boundary demands it too.
    "/api/internal/fx-rates/refresh",
    // THE CALL-SCREENING LOOKUP (David 2026-12-31): Spam Shield in Missed Call Respondr asks whether a
    // ringing number is already a contact or lead here. Internal-only — the shared key, never a
    // session and never a workspace's issued key.
    "/api/v1/internal/contact-lookup",
    // The same internal calendar router is mounted twice — `/api/internal/bookings` and
    // `/api/bookings/internal` (main.rs: "alternative internal calendar creation path outside auth
    // middleware"). Both mounts are named; both demand the key.
    "/api/internal/bookings/calendars",
    "/api/internal/bookings/slots/default",
    "/api/bookings/internal/calendars",
    "/api/bookings/internal/slots/default",
    "/api/portfolio/internal",
    // FunnelSwift's tag-provisioning webhook and the cross-app tag-sync receiver.
    "/api/v1/internal/tag-provision",
    "/api/v1/webhooks/cross-app/tag-sync",
    // PURCHASE → CRM (kanban t_2e9c4d0e, David's design via Muse seq 3057): a selling app posts the
    // moment its payment succeeded, and the receiver writes a contact, a product tag and an audit
    // line into the workspace the credential names. It MOVED to [`DUAL_CREDENTIAL_ROUTES`] (kanban
    // t_7006ae48): the shared key stays its original arm, and a workspace's own issued key is now
    // the alternative. Listed here only for the history of the move; it is NOT internal-only.
    // "/api/v1/webhooks/purchase",
    // The ACCOUNT door beside them (kanban t_e968e9ad): FunnelSwift asks this app to mint the
    // free account for a tagged lead. Same shared key; the handler verifies it itself as well.
    "/api/v1/internal/provision-free-account",
    // The Unified Inbox receiver (kanban t_36cf12d0). It was anonymous in PUBLIC_ROUTES and WRITES a
    // `cs_messages` row for the tenant it resolves from the payload — an anonymous caller could
    // inject messages into any tenant's inbox. The sender is a sibling fleet app (multi-directory),
    // so the shared key is its credential; the handler verifies it too.
    "/api/messages/webhook",
];

/// Routes that answer BOTH credential classes: the app's shared key OR a workspace's own issued key.
///
/// A dual door exists where a spoke must move to BYOK (fleet outbound contract §7) while peers that
/// have not migrated must not change behaviour for one second. The boundary accepts either
/// credential and the handler decides which one it was:
///
/// * `x-internal-key` — the shared arm, byte-for-byte the old behaviour (fail-closed when this
///   server has no key configured). The body names the target workspace, as it always has.
/// * `Authorization: Bearer csk_…` — an issued personal API key. The key resolves the workspace
///   (`external_api::resolve_key`) and the handler refuses a body `tenant_id` that disagrees, so a
///   key for workspace A can never write into workspace B.
///
/// `read_only` keys are still refused on a write method by the boundary's role check (the whole
/// point of the role), because every entry here is also checked against `refused_for_role`.
pub const DUAL_CREDENTIAL_ROUTES: &[&str] = &[
    // PURCHASE → CRM (kanban t_2e9c4d0e, the door; t_7006ae48, the BYOK arm). FunnelSwift's plan
    // purchase is the caller that needed it: it holds a workspace's own key and must stop using
    // the shared INTERNAL_SYNC_KEY for this leg.
    "/api/v1/webhooks/purchase",
];

/// Routes authenticated by an ISSUED PERSONAL API KEY (`Authorization: Bearer` + an opaque `csk_`
/// token), not a JWT.
///
/// The key is opaque; `external_api::resolve_key` hashes it and looks it up in `personal_api_keys`.
/// The boundary therefore only requires that a non-empty bearer be presented — the decision stays
/// where the credential lives, which is exactly the "never widen a caller's reach" rule.
pub const API_KEY_ROUTES: &[&str] = &[
    // IncentiveSwift campaigns inside CoreSwift automations (kanban t_e85434ec): the picker reads the
    // workspace's own connected account's campaigns; picking creates/reads its tracked link; the
    // settings route sets the default click tag. All tenant-scoped by the key like every other door.
    "/api/incentiveswift/status",
    "/api/incentiveswift/refresh",
    "/api/incentiveswift/settings",
    "/api/incentiveswift/connection",
    "/api/incentiveswift/campaign-links",
    "/api/incentiveswift/campaign-links/:link_id",
    "/api/campaigns/steps/:step_id/campaign-links",
    "/api/campaigns/campaign-links/:link_id",
    // VERIFICATION SURFACE (David, 2026-11-27): the Giraudy CEO holds a FULL-access key on this account
    // and could not read a response body to verify a report - the capability existed, the key surface
    // did not reach it. These two reads are what an outside verifier needs to check mail compliance;
    // both are GET, tenant-scoped by the key, and neither counts or exports anything.
    "/api/mail-compliance/suppressions",
    "/api/mail-compliance/overview",
    "/api/external/lists",
    "/api/external/contacts",
    // THE FIELD CATALOGUE (kanban t_8a337e7b): a capture app's field mapper reads what this
    // workspace's contact writer accepts (standard keys + this workspace's active custom fields)
    // and its tag names. Both are GET, tenant-scoped by the key, and write nothing.
    "/api/external/contact-fields",
    "/api/external/tags",
    // THE HUB'S WRITE-BACK DOORS (David 2026-12-31): the conversation note, taking a tag off,
    // putting a contact on a list or taking them off, and a ticket an agent opens. All POST so a
    // read_write_no_delete workspace key can call them; the workspace always comes from the key.
    "/api/external/contacts/:id/notes",
    "/api/external/contacts/:id/tags/remove",
    "/api/external/lists/:list_id/contacts",
    "/api/external/lists/:list_id/contacts/remove",
    "/api/external/tickets",
    // WHICH WORKSPACE IS THIS KEY? (kanban t_7006ae48.) A spoke's BYOK translation: the workspace
    // its own key belongs to, answered from the key. GET, key-scoped, writes nothing.
    "/api/external/whoami",
    // A FREE ACCOUNT FOR AN AGENT HUB CLIENT (audit gap 7.20). The key must belong to a platform
    // administrator and may not be read_only; both are checked in `hub_provision::operator`.
    "/api/external/provision-account",
    "/api/external/provision-account/welcome",
    // WHICH CALENDARS THIS WORKSPACE BOOKS INTO (kanban t_70fd9e01). A GET, tenant-scoped by the key,
    // that answers id/name/slug/duration/timezone/booking_url for a picker. Read-only: it writes
    // nothing, so a `read_only` key may read it like every other catalogue on this surface.
    "/api/external/calendars",
    // The DEAL WRITER (kanban t_2df68850): an outside system creates/updates a deal by its
    // external reference, moves its stage, and sets won/lost. The key resolves the workspace and
    // `external_ref` is unique per workspace, so a re-send updates rather than duplicating.
    "/api/external/deals",
    "/api/external/deals/:external_ref/stage",
    "/api/external/deals/:external_ref/status",
    // THE BOOKING INTAKE (kanban t_49566d49): a spoke creates a booking with the workspace's key,
    // idempotent on external_ref. The key resolves the workspace, so a caller cannot book into
    // another account; a `read_only` key is refused by the role check like every other write.
    "/api/external/bookings",
    // THE COMPANY WRITER (kanban t_f5b95f1b): the SwiftImpact agency → CoreSwift client sync
    // pushes an agency client's BUSINESS with the workspace's key. Find-or-create on lower(name)
    // or domain, so a repeat push leaves ONE companies row; the key resolves the workspace, and a
    // `read_only` key is refused by the role check like every other write arm.
    "/api/external/companies",
    // The data-mapping intake: a sibling app reports one event with the account's issued key. The
    // tenant comes from the key, never from the payload, so a caller cannot name another tenant.
    "/api/data-mapping/events",
    // REGISTERING A MAIL DOMAIN WITH A KEY (Giraudy CEO, 2026-11-27). The whole point of an account key is
    // to let the owner's own tooling run the account, and setting up mail is exactly that - but every
    // `/api/private-email/**` route was session-only, so the CEO's admin MCP key and the population key both
    // got 403 "this route needs a console session" and the last step of the mail setup could not be done by
    // the credential the fleet is meant to use. A key that may WRITE may register/verify a domain; a
    // `read_only` key is still refused by `refused_for_role`, which is the ONE place that decision is made.
    // The list/records arms are included because registering a domain is not one call: you add it, you read
    // the records to publish, then you ask for verification.
    "/api/private-email/domains",
    "/api/private-email/domains/:id",
    "/api/private-email/domains/:id/verify",
    "/api/private-email/domains/:id/records",
    // CUSTOM OBJECTS (migration 204) — the owned no-code backend. These are the ONE class of route
    // in this app that answers BOTH credential classes: `/api/external/**` is key-only, but an agent
    // (MCP) and an application (REST) must read the same rows, so the boundary here asks only for a
    // non-empty bearer and `custom_objects::authenticate` decides which credential it is — an issued
    // `csk_…` key, or a console session JWT. Whichever it is, it resolves to exactly one account and
    // the module reads the tenant from that resolution, never from the request.
    // THE AGENT DOOR (2026-11-25). An AI agent holds an issued key, and the console routes correctly
    // refuse one. Rather than widen a session door, these routes accept EITHER credential and resolve it
    // themselves (`agent_api::authenticate`), exactly as `/api/objects` does. A `read_only` key is still
    // The agent door is ONE forwarder: `/api/agent/<any console path>` authenticates the caller (key or
    // session) and re-issues the request against the console's own handler, so it is one route with a
    // wildcard tail — not thirteen named leaves. The tail is `*rest` in this app's axum 0.7 spelling, and
    // `matches_template` understands a trailing `*` as "one or more remaining segments"; the surfaces it
    // may not reach (`auth`, `personal-keys`, `api-keys`, `keys`, `mcp`, `internal`, and `agent` itself)
    // are refused inside `api_proxy::allowed`, and DELETE never passes the door at all.
    "/api/agent/*rest",
    "/api/mcp",
    "/api/objects",
    "/api/objects/:slug",
    "/api/objects/:slug/schema",
    "/api/objects/:slug/fields",
    "/api/objects/:slug/fields/:id",
    "/api/objects/:slug/records",
    "/api/objects/:slug/records/:id",
    "/api/objects/:slug/audit",
    // THE v1 PRODUCT SURFACE (kanban t_21b29b36, David 2026-12-08). *"they definitely got to be
    // wired to the API and MCP so I can have the CEOs do it for the other accounts."* The tag
    // vocabulary, assignment to a contact, and the analytics that say what they did — reachable with
    // an issued key (a CEO's) as well as a console session (`api_v1::key_or_session`). Every path is
    // tenant-scoped by the key alone: no route here takes a workspace argument, so a key for
    // workspace A cannot name workspace B's rows. The role gate still applies — `read_only` is
    // refused every write arm, `read_write_no_delete` every delete — from the one decision in
    // `refused_for_role`, not from anything in this list.
    "/api/v1/tags",
    "/api/v1/tags/:id",
    "/api/v1/tags/:id/attached",
    "/api/v1/tags/categories",
    "/api/v1/tags/categories/:id",
    "/api/v1/tags/assign",
    "/api/v1/tags/assign/:id",
    "/api/v1/tags/entity/:entity_type/:entity_id",
    "/api/v1/contacts/:id/tags",
    "/api/v1/contacts/:id/tags/:tag_id",
    "/api/v1/analytics/tags",
    "/api/v1/analytics/automations",
    "/api/v1/analytics/attribution",
    "/api/v1/analytics/pipelines",
    "/api/v1/analytics/scores",
    "/api/v1/analytics/contacts",
    // SALE TRACKING (kanban t_5595cd40): the revenue report in three views, one sale in full, and
    // the editable credit window. Reads by key, and a write key may change the window (a read_only
    // key is refused the PATCH by the one role check in `refused_for_role`).
    "/api/v1/analytics/sales",
    "/api/v1/analytics/sales/window",
    "/api/v1/analytics/sales/deal/:id",
    // THE DAILY CALL LIST (kanban t_60fb3c21): today's list (a read), one contact's call history (a
    // read) and the result after a call (a write — a read_only key is refused it by the one role
    // check in `refused_for_role`). Same handlers the console's "Call today" screen calls.
    "/api/v1/call-list/today",
    "/api/v1/call-list/results",
    "/api/v1/call-list/contact/:id",
    // "MARK JOB DONE" AND REFERRALS (kanban t_7b2f3629): the button on a deal and on a booking, the
    // referral list/settings, the personal link and the ready-made automation switch — the SAME
    // handlers the console screens call. Reads by key; a write key may mark done, save settings and
    // switch the automation (a read_only key is refused every write by `refused_for_role`).
    "/api/v1/job-done",
    "/api/v1/job-done/state/:kind/:id",
    "/api/v1/referrals",
    "/api/v1/referrals/settings",
    "/api/v1/referrals/link",
    "/api/v1/referrals/link/:contact_id",
    "/api/v1/referrals/automation",
    // INDUSTRY PACKS (kanban t_57952d51): the same list/preview/load handlers the console screen
    // calls. Reads by key; a write key may load a pack (a read_only key is refused the POST by
    // `refused_for_role`).
    "/api/v1/industry-packs",
    "/api/v1/industry-packs/:code/preview",
    "/api/v1/industry-packs/:code/load",
    // AI NEXT STEP (kanban t_b1f2de71): the contact record's "Next step" box over a workspace key.
    // The box read is a read; generate, approve, dismiss and edit are writes (a read_only key is
    // refused them by `refused_for_role`).
    "/api/v1/next-steps/contact/:contact_id",
    "/api/v1/next-steps/contact/:contact_id/generate",
    "/api/v1/next-steps/:id",
    "/api/v1/next-steps/:id/approve",
    "/api/v1/next-steps/:id/dismiss",
    // MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the report (a read) and "Create follow-up" (a
    // write that leaves ONE draft in the Approvals queue and sends nothing — a read_only key is
    // refused it by `refused_for_role`). The SAME handlers the console's screen calls.
    "/api/v1/money-left/report",
    "/api/v1/money-left/follow-up",
    // MESSAGE CAP (kanban t_3381e438): the account's four cap numbers (read + save), the waiting
    // list, one contact's usage, and the report door MissedCall Respondr posts its marketing texts
    // to. A read_only key reads the three GETs and is refused the PUT and the POST report.
    "/api/v1/message-cap/settings",
    "/api/v1/message-cap/held",
    "/api/v1/message-cap/report",
    "/api/v1/message-cap/contact/:id",
    // QUOTES (kanban t_6adfc57b, Card 4): the quote book over an issued key or a session. A
    // read_only key reads the list, one quote and its PDF; every write (create, edit, send,
    // revise, delete) is refused by the one role gate.
    "/api/v1/quotes",
    "/api/v1/quotes/:id",
    "/api/v1/quotes/:id/send",
    "/api/v1/quotes/:id/revise",
    "/api/v1/quotes/:id/pdf",
    // PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the gallery, groups, prices, variants,
    // images, payment links per price, item report and group revenue. A read_only key reads; every
    // write is refused it by the one role gate.
    "/api/v1/products",
    "/api/v1/products/groups",
    "/api/v1/products/groups/:id",
    "/api/v1/products/prices/:price_id",
    "/api/v1/products/variants/:variant_id",
    "/api/v1/products/images/:image_id",
    "/api/v1/products/revenue",
    "/api/v1/products/examples",
    "/api/v1/products/mappings",
    "/api/v1/products/mappings/:id",
    "/api/v1/products/:id",
    "/api/v1/products/:id/prices",
    "/api/v1/products/:id/variants",
    "/api/v1/products/:id/images",
    "/api/v1/products/:id/payment-links",
    "/api/v1/products/:id/tracked-link",
    "/api/v1/products/:id/report",
    // E-SIGNATURES (kanban t_f606caf8, Card 5): the signature requests over an issued key or a
    // session. A read_only key reads the list, one request and its verify result; every write is
    // refused by the one role gate.
    "/api/v1/esign",
    "/api/v1/esign/from-quote",
    "/api/v1/esign/:id",
    "/api/v1/esign/:id/send",
    "/api/v1/esign/:id/void",
    "/api/v1/esign/:id/pdf",
    "/api/v1/esign/:id/download-link",
    "/api/v1/esign/:id/verify",
    // INVOICES AND PAYMENT LINKS (kanban t_b921e0e6, Card 6): the invoice book and the shareable
    // checkout links over an issued key or a session. A read_only key reads the lists and one
    // invoice/link; every write is refused it by the one role gate.
    // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the subscription book, the
    // reminder approval, the retention switches, the report and the customer-page invoices — over
    // an issued workspace key or a session. Read-only keys read; every write is refused them.
    "/api/v1/subscriptions",
    "/api/v1/subscriptions/report",
    "/api/v1/subscriptions/settings",
    "/api/v1/subscriptions/reminders/preview",
    "/api/v1/subscriptions/reminders/approve",
    "/api/v1/subscriptions/retention",
    "/api/v1/subscriptions/retention/:kind",
    "/api/v1/subscriptions/run-due",
    "/api/v1/subscriptions/:id",
    "/api/v1/subscriptions/:id/cancel",
    "/api/v1/subscriptions/:id/pause",
    "/api/v1/subscriptions/:id/resume",
    "/api/v1/subscriptions/:id/change-price",
    "/api/v1/subscriptions/:id/renewal-date",
    "/api/v1/subscriptions/:id/reminders",
    // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the sponsorship book, the
    // report, one record and its reminders — over an issued workspace key or a session. Read-only
    // keys read; every write (record a sponsorship, move an end date, run the due pass) is refused.
    "/api/v1/sponsorships",
    "/api/v1/sponsorships/report",
    "/api/v1/sponsorships/run-due",
    "/api/v1/sponsorships/:id",
    "/api/v1/sponsorships/:id/end-date",
    // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the bid book, the reminder days and one
    // bid — over an issued workspace key or a session. Read-only keys read; every write (record a
    // bid, move a deadline or a status, change the reminder days) is refused. Nothing here sends.
    "/api/v1/bids",
    "/api/v1/bids/settings",
    "/api/v1/bids/:id",
    // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): the shared library (80 playbooks, 9
    // categories, 16 packs) over an issued workspace key or a session. Read-only keys read the
    // catalogue, a playbook, a pack, the answers, the updates and the report; every write
    // (install, turn on/off, save answers, confirm a Check-first note, accept an update, the admin
    // gates, the tier map and the account picker) is refused them by the one role gate.
    "/api/v1/playbook-library/catalog",
    "/api/v1/playbook-library/answers",
    "/api/v1/playbook-library/packs",
    "/api/v1/playbook-library/packs/:code",
    "/api/v1/playbook-library/packs/:code/install",
    "/api/v1/playbook-library/playbooks/:code",
    "/api/v1/playbook-library/playbooks/:code/install",
    "/api/v1/playbook-library/playbooks/:code/turn-on",
    "/api/v1/playbook-library/playbooks/:code/turn-off",
    "/api/v1/playbook-library/playbooks/:code/confirm-check",
    "/api/v1/playbook-library/playbooks/:code/tier",
    "/api/v1/playbook-library/updates",
    "/api/v1/playbook-library/updates/:code/accept",
    "/api/v1/playbook-library/report",
    "/api/v1/playbook-library/gates",
    "/api/v1/playbook-library/gates/:gate/confirm",
    "/api/v1/playbook-library/accounts",
    // MILESTONE PLAYBOOKS (coreswift-playbooks v1): the per-account sending switch — OFF by
    // default, and the editable daily enrolment cap (25 a day).
    "/api/v1/playbook-library/sending",
    // THE DISPATCH ARM (kanban t_e5e36ed6): the job doors the directory writes a booking into and
    // every movement step behind them. A read_only key may read the job and the contractor list;
    // every write (create, assign, the move steps, the payout door) is refused it by the one role
    // gate. Nothing here is public: a job names a customer.
    "/api/v1/jobs",
    "/api/v1/jobs/:id",
    "/api/v1/jobs/:id/assign",
    "/api/v1/jobs/:id/accept",
    "/api/v1/jobs/:id/en-route",
    "/api/v1/jobs/:id/start",
    "/api/v1/jobs/:id/proof",
    "/api/v1/jobs/:id/complete",
    "/api/v1/jobs/:id/cancel",
    "/api/v1/jobs/:id/offer-to-all",
    "/api/v1/jobs/:id/payout/settle",
    "/api/v1/contractors",
    // A SUBCONTRACTOR'S RECORD AND WORK HISTORY (David 2026-12-31): the directory reads these over
    // its issued key, so they are key-facing exactly like the contractor list above.
    "/api/v1/contractors/:id",
    "/api/v1/contractors/:id/jobs",
    // THE DISPATCH SWITCH (kanban t_e5e36ed6): whether dispatch is on for this account and how long
    // a subcontractor has to accept a job — read over a key, written over a key by a key that is
    // allowed to write (a read_only key reads it and is refused the PUT by the one role gate).
    "/api/v1/dispatch/settings",
    "/api/v1/invoices",
    "/api/v1/invoices/from-quote",
    "/api/v1/invoices/payment-links",
    "/api/v1/invoices/payment-links/:id",
    // Discount codes (kanban t_c90937c7, Card 6B): the code book over an issued key or a session.
    "/api/v1/invoices/coupons",
    "/api/v1/invoices/coupons/:id",
    "/api/v1/invoices/:id",
    "/api/v1/invoices/:id/send",
    "/api/v1/invoices/:id/void",
    "/api/v1/invoices/:id/payments",
    "/api/v1/invoices/:id/refund",
    // DIGITAL DELIVERY (kanban t_134285b1, Card 6F): the same handlers the Deliveries cards call,
    // reached by an issued workspace key — the product deliverables book and the per-purchase
    // download access. A read_only key reads the GETs (is_read_only_allowed rides is_api_key_route)
    // and is refused every write; a read_write_no_delete key sees no DELETE here but one.
    "/api/v1/invoices/deliverables",
    "/api/v1/invoices/deliverables/files/:file_id",
    "/api/v1/invoices/deliverables/:product_id",
    "/api/v1/invoices/deliverables/:product_id/files",
    "/api/v1/invoices/deliverables/:product_id/links",
    "/api/v1/invoices/deliveries",
    "/api/v1/invoices/deliveries/:id",
    "/api/v1/invoices/deliveries/:id/revoke",
    "/api/v1/invoices/deliveries/:id/restore",
    "/api/v1/invoices/deliveries/:id/resend",
    // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): the four-step setup that creates a
    // NORMAL automation in draft, the preview count and the report, over an issued key or a
    // session. A read_only key reads the options, preview, list and report; every write on the
    // same prefix is refused it by the one role gate.
    // MILESTONE PLAYBOOKS (audit gap 12.8): the console's own handlers, over a key.
    "/api/v1/milestones",
    "/api/v1/milestones/settings",
    "/api/v1/milestones/signals",
    "/api/v1/milestones/closing-soon",
    "/api/v1/milestones/runs/:id/stop",
    "/api/v1/milestones/:code/install",
    "/api/v1/milestones/:code",
    "/api/v1/milestones/:code/turn-on",
    "/api/v1/milestones/:code/turn-off",
    "/api/v1/win-back/options",
    "/api/v1/win-back/preview",
    "/api/v1/win-back/rules",
    "/api/v1/win-back/rules/:id",
    "/api/v1/win-back/rules/:id/report",
    "/api/v1/win-back/rules/:id/run",
    // THE TEMPLATE LIBRARY, PLAYBOOK STORE AND EVENT INBOX (kanban t_cf475ea4). Same shape as the
    // tag surface above: one credential layer in `api_v1::key_or_session`, and the SAME handlers the
    // console calls. A key for workspace A cannot name workspace B's rows — no route takes a
    // workspace argument — and the role gate refuses a read_only key every write arm.
    "/api/v1/templates",
    "/api/v1/templates/capacity",
    "/api/v1/templates/categories",
    "/api/v1/templates/categories/:id",
    "/api/v1/templates/:id",
    "/api/v1/templates/:id/install",
    // The library's newer doors (kanban t_bed661fe): one template read with its merge fields,
    // clone an editable copy, and add the seeded packs a workspace is missing. Same credential
    // layer and the same handlers the console calls; no route here activates or sends.
    "/api/v1/templates/:id/clone",
    "/api/v1/templates/catalogue/refresh",
    "/api/v1/playbooks",
    "/api/v1/playbooks/:id",
    "/api/v1/playbooks/:id/versions",
    "/api/v1/sequence-events",
    "/api/v1/sequence-events/doors",
    "/api/v1/sequence-events/test",
    // THE OPERATOR AGENTS' DRAFT QUEUE (kanban t_ab92eb5a). An agent holds its own workspace key
    // (`agent:content` …) and writes drafts; a PERSON approves them. Both credentials reach the same
    // handlers through `agent_drafts::key_or_session`, the workspace comes from the key (no route
    // takes a workspace argument), and the ONE role gate in `refused_for_role` is what refuses a
    // `read_only` key every write arm — approve included, which is the card's proof arm. Approval is
    // the only path to a transport, so a key that could approve would be a key that can send.
    "/api/agent-drafts",
    "/api/agent-drafts/generate",
    "/api/agent-drafts/summary",
    "/api/agent-drafts/:id",
    "/api/agent-drafts/:id/approve",
    "/api/agent-drafts/:id/decline",
    // THE LEGAL LIBRARY (fleet standard, 2026-12-15): the console's read/update of the account
    // legal defaults and the per-item override are reachable with the workspace's own csk_ key as
    // well as a session, so every console action has an API-key door (and an MCP tool).
    "/api/legal-library/documents",
    "/api/legal-library/documents/:doc_key",
    "/api/legal-library/surfaces",
    "/api/legal-library/surfaces/:surface",
    "/api/legal-library/items/:item_kind/:item_id",
    "/api/legal-library/items/:item_kind/:item_id/override/:doc_key",
    // THE MEDIA LIBRARY (kanban t_0db3e0ed): account-level logos, email images and avatars stored
    // once. The console's list/upload/get/rename/publish/replace/delete/use arms are reachable
    // with the workspace's own csk_ key as well as a session, so every console action has an
    // API-key door (and an MCP tool). A read_only key may read (GET) and is refused every write.
    "/api/media-library/assets",
    "/api/media-library/assets/:id",
    "/api/media-library/assets/:id/content",
    "/api/media-library/assets/:id/use",
    "/api/media-library/assets/:id/signed-url",
    // CARD 21 — the calendar add-on's own API for a customer's app. The credential is the add-on's
    // account key (`cswk_...`, SHA-256 hashed at rest, scoped, revocable, rate-limited), checked by
    // the crate's own door; the boundary only needs a bearer, exactly like /api/mcp. The MCP server
    // sits beside them on its own path (see SELF_AUTHENTICATING_ROUTES).
    "/api/v1/calendars",
    "/api/v1/calendars/:cal",
    "/api/v1/calendars/:cal/availability",
    "/api/v1/bookings",
    "/api/v1/bookings/:id",
    "/api/v1/bookings/:id/reschedule",
    "/api/v1/bookings/:id/cancel",
    "/api/calendar-options/mcp",
    // CONSENT, SUPPRESSION AND IDENTITY (kanban t_fae4f6a9): the 25 named routes under
    // /api/consent forward to this account's own credential in the shared consent service. Every
    // handler takes a console session OR an issued key, scopes by the account the credential
    // names, and refuses a body that names a tenant.
    "/api/consent/identities/resolve",
    "/api/consent/identities/search",
    "/api/consent/identities/merge",
    "/api/consent/identities/:id/split",
    "/api/consent/identities/:id/identifiers",
    "/api/consent/identities/:id/identifiers/:identifier_id/unlink",
    "/api/consent/identities/:id/permissions",
    "/api/consent/identities/:id/events",
    "/api/consent/identities/:id/warm-eligibility",
    "/api/consent/identities/:id/export",
    "/api/consent/identities/:id/legal-holds",
    "/api/consent/identities/:id/erasure-requests",
    "/api/consent/legal-holds/:id/release",
    "/api/consent/erasure-requests/:id/approve",
    "/api/consent/events/consent",
    "/api/consent/events/suppression",
    "/api/consent/events/engagement",
    "/api/consent/checks",
    "/api/consent/checks/batch",
    "/api/consent/checks/:id",
    "/api/consent/match-reviews",
    "/api/consent/match-reviews/:id/dismiss",
    "/api/consent/imports",
    "/api/consent/imports/:id",
    // THE ACCOUNT'S OWN CONSENT-LAYER CONNECTION (kanban t_1cddfe59): read the connection state,
    // connect/reconnect with the account's consent-layer admin credential, rotate the working
    // credential, disconnect. Session or issued key; the account comes from that credential, and
    // every change is an account-administrator action enforced inside the handler.
    "/api/consent/connection",
    "/api/consent/connection/rotate",
    // THE ACCOUNT'S OWN CONSENT WORDING + CAPTURE EVIDENCE (kanban t_7832c786): the exact sentence
    // shown on the public newsletter page and the lead form, edited in one place, and the answers
    // the forms recorded. Local routes (not proxied); the change arm is an account-administrator
    // action enforced inside the handler.
    "/api/consent/wording",
    "/api/consent/captures",
];

/// The ONLY (method, path) pairs a `read_only` issued key may reach (kanban t_ce51cf34).
///
/// A `read_only` key is a workspace key minus the pen: the role used to be enforced by the MCP door
/// alone, so the same key still created, updated and deleted through `/api/objects/**` and the write
/// arms of `/api/external/**`. The two doors must agree on what "read" means, so the REST half is
/// decided here — where the routes are already enumerated — rather than by a blanket
/// `method == GET`, because this app's issued-key surface also carries POSTs that ARE writes
/// (`/api/external/contacts`, `/api/data-mapping/events`). A route added later is refused by
/// DEFAULT (the safe direction) until somebody lists it here.
pub const READ_ONLY_KEY_ROUTES: &[(&str, &str)] = &[
    // The one read on the lead-capture surface an agent may make: what lists exist.
    ("GET", "/api/external/lists"),
    // Custom Objects — the four GET handlers on the REST door (`src/custom_objects/mod.rs`).
    ("GET", "/api/objects"),
    ("GET", "/api/objects/:slug/schema"),
    ("GET", "/api/objects/:slug/records"),
    ("GET", "/api/objects/:slug/audit"),
    // The v1 product surface's READ arms (kanban t_21b29b36): a `read_only` key may see the
    // vocabulary, the assignments on a contact, and every analytics view — and nothing else. The
    // writes on the same paths stay refused by `refused_for_role` (the one decision), so a read-only
    // CEO key cannot build vocabulary or move a tag.
    ("GET", "/api/v1/tags"),
    ("GET", "/api/v1/tags/:id"),
    ("GET", "/api/v1/tags/:id/attached"),
    ("GET", "/api/v1/tags/categories"),
    ("GET", "/api/v1/tags/entity/:entity_type/:entity_id"),
    ("GET", "/api/v1/contacts/:id/tags"),
    ("GET", "/api/v1/analytics/tags"),
    ("GET", "/api/v1/analytics/automations"),
    ("GET", "/api/v1/analytics/attribution"),
    ("GET", "/api/v1/analytics/pipelines"),
    ("GET", "/api/v1/analytics/scores"),
    ("GET", "/api/v1/analytics/contacts"),
    // SALE TRACKING (kanban t_5595cd40): the revenue report and one sale's credit are reads.
    ("GET", "/api/v1/analytics/sales"),
    ("GET", "/api/v1/analytics/sales/window"),
    ("GET", "/api/v1/analytics/sales/deal/:id"),
    // THE DAILY CALL LIST (kanban t_60fb3c21): the list and a contact's call history are reads. The
    // POST that saves a result after a call is NOT here — a read_only key is refused it.
    ("GET", "/api/v1/call-list/today"),
    ("GET", "/api/v1/call-list/contact/:id"),
    // "MARK JOB DONE" AND REFERRALS (kanban t_7b2f3629): the two reads (the mark's state, the
    // referral list/settings/link) are reads; every write on the same paths is refused a read_only key.
    ("GET", "/api/v1/job-done/state/:kind/:id"),
    ("GET", "/api/v1/referrals"),
    ("GET", "/api/v1/referrals/settings"),
    ("GET", "/api/v1/referrals/link/:contact_id"),
    // INDUSTRY PACKS (kanban t_57952d51): the list and a preview are reads; the load POST on the
    // same prefix is refused a read_only key.
    ("GET", "/api/v1/industry-packs"),
    ("GET", "/api/v1/industry-packs/:code/preview"),
    // AI NEXT STEP (kanban t_b1f2de71): the saved suggestion for one contact is a read; generating,
    // approving, dismissing and editing on the same prefix are refused a read_only key.
    ("GET", "/api/v1/next-steps/contact/:contact_id"),
    // MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the report is a read; the follow-up POST on the
    // same prefix is refused a read_only key.
    ("GET", "/api/v1/money-left/report"),
    // MESSAGE CAP (kanban t_3381e438): the settings, the waiting list and one contact's usage are
    // reads; the PUT settings and the POST report on the same prefix are refused a read_only key.
    ("GET", "/api/v1/message-cap/settings"),
    ("GET", "/api/v1/message-cap/held"),
    ("GET", "/api/v1/message-cap/contact/:id"),
    // QUOTES (kanban t_6adfc57b, Card 4): reads for a read_only key; the writes on the same
    // prefix (create, edit, send, revise, delete) are refused it.
    ("GET", "/api/v1/quotes"),
    ("GET", "/api/v1/quotes/:id"),
    ("GET", "/api/v1/quotes/:id/pdf"),
    // E-SIGNATURES (kanban t_f606caf8, Card 5): the reads a read_only key may make; the writes on
    // the same prefix are refused it.
    ("GET", "/api/v1/esign"),
    ("GET", "/api/v1/esign/:id"),
    ("GET", "/api/v1/esign/:id/pdf"),
    ("GET", "/api/v1/esign/:id/download-link"),
    ("GET", "/api/v1/esign/:id/verify"),
    // INVOICES AND PAYMENT LINKS (kanban t_b921e0e6, Card 6): the reads a read_only key may make.
    // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the reads a read_only key
    // may make; the writes on the same prefix are refused it.
    ("GET", "/api/v1/subscriptions"),
    ("GET", "/api/v1/subscriptions/report"),
    ("GET", "/api/v1/subscriptions/settings"),
    ("GET", "/api/v1/subscriptions/reminders/preview"),
    ("GET", "/api/v1/subscriptions/retention"),
    ("GET", "/api/v1/subscriptions/:id"),
    // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the reads a read_only key may
    // make; the writes on the same prefix are refused it.
    ("GET", "/api/v1/sponsorships"),
    ("GET", "/api/v1/sponsorships/report"),
    ("GET", "/api/v1/sponsorships/:id"),
    // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the reads a read_only key may make; the
    // writes on the same prefix are refused it.
    ("GET", "/api/v1/bids"),
    ("GET", "/api/v1/bids/settings"),
    ("GET", "/api/v1/bids/:id"),
    // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): the reads a read_only key may make;
    // every write on the same prefix is refused it.
    ("GET", "/api/v1/playbook-library/catalog"),
    ("GET", "/api/v1/playbook-library/answers"),
    ("GET", "/api/v1/playbook-library/packs"),
    ("GET", "/api/v1/playbook-library/packs/:code"),
    ("GET", "/api/v1/playbook-library/playbooks/:code"),
    ("GET", "/api/v1/playbook-library/updates"),
    ("GET", "/api/v1/playbook-library/report"),
    ("GET", "/api/v1/playbook-library/gates"),
    ("GET", "/api/v1/playbook-library/sending"),
    // THE DISPATCH ARM (kanban t_e5e36ed6): the reads a read_only key may make; the creates and
    // every status move on the same prefix are refused it.
    ("GET", "/api/v1/jobs"),
    ("GET", "/api/v1/jobs/:id"),
    ("GET", "/api/v1/contractors"),
    ("GET", "/api/v1/contractors/:id"),
    ("GET", "/api/v1/contractors/:id/jobs"),
    ("GET", "/api/v1/dispatch/settings"),
    ("GET", "/api/v1/invoices"),
    ("GET", "/api/v1/invoices/:id"),
    ("GET", "/api/v1/invoices/payment-links"),
    ("GET", "/api/v1/invoices/payment-links/:id"),
    ("GET", "/api/v1/invoices/coupons"),
    ("GET", "/api/v1/invoices/coupons/:id"),
    // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): the reads a read_only key may make.
    ("GET", "/api/v1/milestones"),
    ("GET", "/api/v1/milestones/closing-soon"),
    ("GET", "/api/v1/win-back/options"),
    ("GET", "/api/v1/win-back/preview"),
    ("GET", "/api/v1/win-back/rules"),
    ("GET", "/api/v1/win-back/rules/:id/report"),
    // The library/store/inbox reads a read_only key may make (kanban t_cf475ea4).
    ("GET", "/api/v1/templates"),
    ("GET", "/api/v1/templates/capacity"),
    ("GET", "/api/v1/templates/:id"),
    ("GET", "/api/v1/playbooks"),
    ("GET", "/api/v1/playbooks/:id"),
    ("GET", "/api/v1/sequence-events"),
    ("GET", "/api/v1/sequence-events/doors"),
    // CONSENT, SUPPRESSION AND IDENTITY (kanban t_fae4f6a9): a read_only key may look up a
    // decision, read permission summary / timeline, and SEARCH (a POST that writes nothing).
    // Every other consent arm — resolve, events, checks, merge/split, export, legal hold, erasure,
    // imports — is refused to a read_only key at the boundary.
    ("GET", "/api/consent/identities/:id/permissions"),
    ("GET", "/api/consent/identities/:id/events"),
    ("GET", "/api/consent/checks/:id"),
    // The connection STATE read (kanban t_1cddfe59): no token, so a read_only key may read it;
    // every change arm (PUT / DELETE / rotate) stays refused to a read_only key at the boundary.
    ("GET", "/api/consent/connection"),
    // The wording and the capture evidence are reads; the wording CHANGE (PUT) stays refused to a
    // read_only key at the boundary (kanban t_7832c786).
    ("GET", "/api/consent/wording"),
    ("GET", "/api/consent/captures"),
];

/// May a `read_only` issued key use this (method, path)?
///
/// Only the pairs in [`READ_ONLY_KEY_ROUTES`]; `HEAD` rides with `GET` (axum answers it from the
/// same handler). A trailing slash is normalised because `nest("/api/objects", …)` answers both
/// `/api/objects` and `/api/objects/`.
pub fn is_read_only_allowed(method: &str, path: &str) -> bool {
    let read = method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD");
    if !read {
        return false;
    }
    let trimmed = path.trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };
    // A READ-ONLY KEY MAY READ ANYTHING THE KEY SURFACE SERVES (David, 2026-11-27). It used to be
    // limited to a narrow allowlist, and the result was incoherent: GET /api/external/contacts answered
    // 403 "this key is read-only — use a workspace key to write" — a credential named read-only refusing
    // to read. The allowlist is kept as the explicit arm, and any other path the key surface serves is
    // readable too; a WRITE is still refused, which is the only thing "read-only" should mean.
    READ_ONLY_KEY_ROUTES
        .iter()
        .any(|(m, t)| *m == "GET" && matches_template(t, path))
        || is_api_key_route(path)
}

/// Is `path` (a concrete request path) one of the committed public templates?
pub fn is_public_route(path: &str) -> bool {
    PUBLIC_ROUTES.iter().any(|t| matches_template(t, path))
}

/// Is `path` one of the committed internal templates (shared key required)?
pub fn is_internal_route(path: &str) -> bool {
    INTERNAL_ROUTES.iter().any(|t| matches_template(t, path))
}

/// Is `path` one of the issued-API-key routes?
pub fn is_api_key_route(path: &str) -> bool {
    API_KEY_ROUTES.iter().any(|t| matches_template(t, path))
}

/// Is `path` a door that accepts the shared key OR a workspace's own issued key?
pub fn is_dual_credential_route(path: &str) -> bool {
    DUAL_CREDENTIAL_ROUTES
        .iter()
        .any(|t| matches_template(t, path))
}

/// Routes whose HANDLER is the credential boundary, so the global middleware must not answer first.
///
/// The MCP door (`POST /api/mcp`, `src/mcp_door`) resolves the credential itself on EVERY request —
/// hash + live `personal_api_keys` row + live workspace + the app's canonical session checks — and
/// answers a 401 as a JSON-RPC error (`-32001`), which is the only shape an MCP client can parse.
/// The global boundary runs BEFORE routing, so without this exemption its generic JSON body
/// (`{"error": "Authentication required"}`) replaces the protocol answer and the door can never pass
/// its own conformance probe. Nothing is widened: the door cannot serve a call without a resolved
/// caller, and it is still listed in [`API_KEY_ROUTES`], so the census keeps treating it as private.
// AFFILIATE PROVISIONING RECEIVER (CEO card t_080ad5a1): the handler verifies an HMAC over timestamp+body and refuses everything when AFFILIATE_HMAC_SECRET is unset, so IT is the credential boundary. Without this exemption the global middleware answers 401 "Authentication required" before the handler ever runs, which made a fully built receiver unreachable - measured, not inferred: a correctly signed request with a valid idempotency key was refused 401 and created nothing.
pub const SELF_AUTHENTICATING_ROUTES: &[&str] = &[
    "/api/mcp",
    "/api/internal/provision",
    // CARD 21: the calendar add-on's MCP server resolves its own `cswk_` account key and answers an
    // MCP-shaped 401 for a missing / wrong / revoked one — the generic boundary body would be
    // unparseable for an MCP client. Nothing is widened: every tool call needs a resolved caller.
    "/api/calendar-options/mcp",
];
// Recompiled on purpose (2026-12-12): the running binary answered /api/internal/provision with the generic
// boundary refusal while /api/mcp answered in its own protocol shape, i.e. the mechanism works and this
// entry was not in the artifact. Touching the file forces a fresh compile rather than another silent reuse.

/// Is this path served by a handler that resolves its own credential?
pub fn is_self_authenticating(path: &str) -> bool {
    SELF_AUTHENTICATING_ROUTES
        .iter()
        .any(|t| matches_template(t, path))
}

/// Does this request path belong to the surface the credential boundary covers?
///
/// `/api/**` is the API surface; `/inbound/**` is the machine-receiver surface (previously ungated
/// at any level). Everything else the router mounts is a SERVED surface — the SPA (`/`), the public
/// tracked-link redirect (`/track/:slug`) and the customer-facing support portal plus its widget
/// script (`/s/:tenant_id/**`). Those render for an anonymous visitor, read no credential and return
/// no tenant data of their own (`/s/:tenant_id/support` renders an empty shell; the X-Support-Token
/// that authorises the portal's JSON lives in a header and is checked by `tickets::portal`), so they
/// stay outside the boundary. The census of them is in the module docs and pinned by a test.
pub fn is_guarded_path(path: &str) -> bool {
    path == "/api"
        || path.starts_with("/api/")
        || path == "/inbound"
        || path.starts_with("/inbound/")
}

/// Does one template match one concrete path?
///
/// Segment-wise: the split lengths must agree and every template segment is either a `:param`
/// (any one non-empty segment) or the identical literal. Deliberately stricter than a string
/// prefix — `/api/widgetsX` is a different route and must not be caught, and a template can never
/// accidentally swallow a longer path.
fn matches_template(template: &str, path: &str) -> bool {
    let t: Vec<&str> = template.split('/').collect();
    let p: Vec<&str> = path.split('/').collect();
    // A trailing `*name` is the ONE prefix-shaped arm, and it exists for exactly one surface: the agent
    // door (`/api/agent/*rest`), which forwards every console path it is allowed to reach. It matches one
    // or more remaining segments, never zero (`/api/agent` alone is not a route) and never a bare
    // `starts_with` across a segment boundary (`/api/agentX/...` is a different path).
    if let Some(last) = t.last() {
        if last.starts_with('*') {
            let head = &t[..t.len() - 1];
            if p.len() <= head.len() {
                return false;
            }
            return head.iter().zip(p.iter()).all(|(tseg, pseg)| {
                if tseg.strip_prefix(':').is_some() {
                    !pseg.is_empty()
                } else {
                    tseg == pseg
                }
            });
        }
    }
    if t.len() != p.len() {
        return false;
    }
    t.iter().zip(p.iter()).all(|(tseg, pseg)| {
        if tseg.strip_prefix(':').is_some() {
            !pseg.is_empty()
        } else {
            tseg == pseg
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{
        is_api_key_route, is_dual_credential_route, is_guarded_path, is_internal_route,
        is_public_route, is_read_only_allowed, is_self_authenticating, matches_template,
        API_KEY_ROUTES, DUAL_CREDENTIAL_ROUTES, INTERNAL_ROUTES, PUBLIC_ROUTES,
        READ_ONLY_KEY_ROUTES, SELF_AUTHENTICATING_ROUTES,
    };

    /// A `read_only` key is read-only on BOTH doors (kanban t_ce51cf34). Pin the REST half: the
    /// read arms answer, every write arm of `/api/objects/**` and `/api/external/**` refuses, and a
    /// GET on an unlisted path refuses too (the allowlist, not the method, is the authority).
    #[test]
    fn a_read_only_key_may_only_reach_the_read_arms() {
        // ── allowed ───────────────────────────────────────────────────────────────────────────
        assert!(is_read_only_allowed("GET", "/api/external/lists"));
        assert!(is_read_only_allowed("GET", "/api/objects"));
        assert!(is_read_only_allowed("GET", "/api/objects/"));
        assert!(is_read_only_allowed("HEAD", "/api/objects"));
        assert!(is_read_only_allowed("GET", "/api/objects/orders/schema"));
        assert!(is_read_only_allowed("GET", "/api/objects/orders/records"));
        assert!(is_read_only_allowed("GET", "/api/objects/orders/audit"));

        // ── Custom Objects, every write arm ───────────────────────────────────────────────────
        assert!(!is_read_only_allowed("POST", "/api/objects"));
        assert!(!is_read_only_allowed("PATCH", "/api/objects/orders"));
        assert!(!is_read_only_allowed("DELETE", "/api/objects/orders"));
        assert!(!is_read_only_allowed("POST", "/api/objects/orders/fields"));
        assert!(!is_read_only_allowed(
            "PATCH",
            "/api/objects/orders/fields/3f2a6c1e"
        ));
        assert!(!is_read_only_allowed(
            "DELETE",
            "/api/objects/orders/fields/3f2a6c1e"
        ));
        assert!(!is_read_only_allowed("POST", "/api/objects/orders/records"));
        assert!(!is_read_only_allowed(
            "PATCH",
            "/api/objects/orders/records/9b1c7d2e"
        ));
        assert!(!is_read_only_allowed(
            "DELETE",
            "/api/objects/orders/records/9b1c7d2e"
        ));

        // ── the /api/external write arms, plus the data-mapping intake ────────────────────────
        assert!(!is_read_only_allowed("POST", "/api/external/contacts"));
        // the company writer is a WRITE arm: a read-only key must stay refused (kanban t_f5b95f1b)
        assert!(!is_read_only_allowed("POST", "/api/external/companies"));
        assert!(is_api_key_route("/api/external/companies"));
        assert!(!is_read_only_allowed("POST", "/api/external/deals"));
        assert!(!is_read_only_allowed(
            "PATCH",
            "/api/external/deals/quote-42/stage"
        ));
        assert!(!is_read_only_allowed(
            "POST",
            "/api/external/deals/quote-42/status"
        ));
        assert!(!is_read_only_allowed("POST", "/api/data-mapping/events"));

        // ── default deny: a path the issued-key surface does not serve is not a read ──────────
        assert!(!is_read_only_allowed("GET", "/api/external/anything"));
        // NOT default-denied any more: a GET to a path the key surface serves is a READ, whatever
        // method the surface actually carries. The router answers 405 for a method it does not serve,
        // so nothing is exposed - and refusing the read was the defect (measured: a read_only key on
        // GET /api/external/contacts answered 403 "this key is read-only - use a workspace key to
        // write"). "Read-only" may not mean "cannot read".
        assert!(is_read_only_allowed("GET", "/api/data-mapping/events"));
    }

    /// One `nest(prefix, module::func(..))` in main.rs, with that module's source embedded at
    /// compile time and the router function to scan. Every mount in this app happens either
    /// directly in `main.rs` or through exactly one of these nests (measured 2026-11-11: the whole
    /// tree contains 55 `.nest(` calls, main.rs holds all of them, and this table names all 55), so
    /// two levels is the whole shape. A nest whose target is not a named function — an inline
    /// `Router::new()` — cannot be resolved here and its leaf would be mis-read as a ROOT mount,
    /// which is why `private_email::webhook_handler::sendgrid_router` exists as a function.
    struct Nest {
        prefix: &'static str,
        src: &'static str,
        func: &'static str,
    }

    const NESTS: &[Nest] = &[
        // The growth module (kanban t_95b5125d): the session router and its two ANONYMOUS surfaces.
        // Two rows, two prefixes, ONE file — without them the census cannot see either mount and the
        // public allowlist entry reads as a route nothing serves.
        // The TRAINING LIBRARY (kanban t_e0d1f5d5): every arm is session-only and plan-gated
        // in-handler, so it is on NO allowlist — an anonymous call is refused at the boundary with
        // the same 401 as any other private route, which is exactly the card's first proof arm.
        Nest {
            prefix: "/api/training",
            src: include_str!("../training/mod.rs"),
            func: "router",
        },
        // The FEEDBACK queue (2026-12-04): two paths (`/` submit+read, `/:id` the operator's state
        // change), both behind the router's own auth middleware. A mount the table cannot see is a
        // surface nobody checks, so it is listed even though neither path joins an allowlist.
        // The OPERATOR AGENTS' draft queue (kanban t_ab92eb5a): five paths, both credentials, role
        // gate from the one decision. Listed here because a mount this table cannot see is a surface
        // nobody checks — and these five are on the key allowlist above.
        Nest {
            prefix: "/api/agent-drafts",
            src: include_str!("../agent_drafts/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/feedback",
            src: include_str!("../feedback.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/growth",
            src: include_str!("../growth/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/public/growth",
            src: include_str!("../growth/mod.rs"),
            func: "public_router",
        },
        // The per-account LEGAL LIBRARY (fleet standard, 2026-12-15): the console router (session
        // or csk_ key) and its one anonymous public read. Listed so the mounted-route census and the
        // allowlist check see both surfaces.
        Nest {
            prefix: "/api/legal-library",
            src: include_str!("../legal_library/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/public/legal",
            src: include_str!("../legal_library/mod.rs"),
            func: "public_router",
        },
        // The per-account MEDIA LIBRARY (kanban t_0db3e0ed): the console router (session or csk_
        // key) and its one anonymous read of a published asset. Listed so the mounted-route census
        // and the allowlist check see both surfaces.
        Nest {
            prefix: "/api/media-library",
            src: include_str!("../media_library/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/public/media",
            src: include_str!("../media_library/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/auth",
            src: include_str!("../auth/mod.rs"),
            func: "router",
        },
        // The SAME auth router mounted a second time at the fleet-standard prefix (David,
        // 2026-11-26). Two rows, ONE router: the census must count both mount points, because the
        // credential boundary sees a request to either. A mount this table cannot see is a surface
        // nobody reviews.
        Nest {
            prefix: "/api/v1/auth",
            src: include_str!("../auth/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/account",
            src: include_str!("../account/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/profile",
            src: include_str!("../profile/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/contacts",
            src: include_str!("../contacts/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/data-mapping",
            src: include_str!("../data_mapping/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/csv",
            src: include_str!("../csv_handler.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/internal/contacts",
            src: include_str!("../contacts_internal.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/account-match",
            src: include_str!("../account_match/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/companies",
            src: include_str!("../companies/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/pipelines",
            src: include_str!("../pipelines/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/tags",
            src: include_str!("../tags/mod.rs"),
            func: "routes",
        },
        // THE v1 PRODUCT SURFACE (kanban t_21b29b36): the same tag arms mounted a second time at
        // the fleet-standard prefix, where an ISSUED KEY is a credential too. Two rows, one router —
        // the census must count both mount points because the boundary sees a request to either.
        Nest {
            prefix: "/api/v1/tags",
            src: include_str!("../tags/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1",
            src: include_str!("../api_v1/mod.rs"),
            func: "contacts_router",
        },
        Nest {
            prefix: "/api/scoring",
            src: include_str!("../scoring/mod.rs"),
            func: "router",
        },
        // The workspace task list (kanban t_97689541): seven session-only mounts on `/api**`.
        Nest {
            prefix: "/api/tasks",
            src: include_str!("../tasks/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/lists",
            src: include_str!("../lists/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/internal/lists",
            src: include_str!("../lists_internal.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/messages",
            src: include_str!("../messages/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/internal/tenants",
            src: include_str!("../tenants_internal.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/internal/tags",
            src: include_str!("../tags/internal_handler.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/integrations",
            src: include_str!("../integrations/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/integration-center",
            src: include_str!("../integration_center.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api",
            src: include_str!("../provider_keys/mod.rs"),
            func: "router",
        },
        // The processor slots, the active-processor setting and the per-slot test connection
        // (kanban t_4241f51d). One prefix, three routes.
        Nest {
            prefix: "/api/payment-processors",
            src: include_str!("../payment_processors/mod.rs"),
            func: "router",
        },
        // The three signed receivers. Public, and therefore counted: a mount this table cannot see is
        // a surface nobody reviews.
        Nest {
            prefix: "/api/payment-webhooks",
            src: include_str!("../payment_processors/webhooks.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/external",
            src: include_str!("../external_api.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/deals",
            src: include_str!("../deals/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/personal-api-keys",
            src: include_str!("../personal_api_keys.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/analytics",
            src: include_str!("../analytics/mod.rs"),
            func: "routes",
        },
        // The same analytics arms, key-reachable (kanban t_21b29b36).
        Nest {
            prefix: "/api/v1/analytics",
            src: include_str!("../analytics/mod.rs"),
            func: "routes",
        },
        // THE DAILY CALL LIST (kanban t_60fb3c21): the console's "Call today" router and the
        // issued-key `/api/v1/call-list` nest, both over ONE handler set.
        Nest {
            prefix: "/api/call-list",
            src: include_str!("../call_list/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/call-list",
            src: include_str!("../call_list/mod.rs"),
            func: "routes",
        },
        // "MARK JOB DONE" AND REFERRALS (kanban t_7b2f3629): the console mounts and the issued-key
        // `/api/v1` nests, both over ONE handler set (`routes()`), so the census sees every arm.
        Nest {
            prefix: "/api/job-done",
            src: include_str!("../job_done/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/job-done",
            src: include_str!("../job_done/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/referrals",
            src: include_str!("../referrals/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/referrals",
            src: include_str!("../referrals/mod.rs"),
            func: "routes",
        },
        // INDUSTRY PACKS (kanban t_57952d51): the console mount (session), its anonymous catalogue
        // for the signup form, and the issued-key `/api/v1` nest — ONE handler set, three rows.
        Nest {
            prefix: "/api/industry-packs",
            src: include_str!("../industry_packs/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/industry-packs",
            src: include_str!("../industry_packs/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/v1/industry-packs",
            src: include_str!("../industry_packs/mod.rs"),
            func: "routes",
        },
        // AI NEXT STEP (kanban t_b1f2de71): the console mount (session) and the issued-key
        // `/api/v1` nest — ONE handler set, two rows.
        Nest {
            prefix: "/api/next-steps",
            src: include_str!("../next_step/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/next-steps",
            src: include_str!("../next_step/mod.rs"),
            func: "routes",
        },
        // MONEY LEFT ON THE TABLE (kanban t_8b1f5c98): the console mount (session) and the
        // issued-key `/api/v1` nest — ONE handler set, two rows.
        Nest {
            prefix: "/api/money-left",
            src: include_str!("../money_left/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/money-left",
            src: include_str!("../money_left/mod.rs"),
            func: "routes",
        },
        // MESSAGE CAP (kanban t_3381e438): the console mount (session) and the issued-key `/api/v1`
        // nest — ONE handler set, two rows.
        Nest {
            prefix: "/api/message-cap",
            src: include_str!("../message_cap/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/message-cap",
            src: include_str!("../message_cap/mod.rs"),
            func: "routes",
        },
        // QUOTES (kanban t_6adfc57b, Card 4): the console mount (session), the issued-key
        // `/api/v1` nest and the customer's anonymous door — ONE handler set, three rows.
        Nest {
            prefix: "/api/quotes",
            src: include_str!("../quotes/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/quotes",
            src: include_str!("../quotes/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/public/quotes",
            src: include_str!("../quotes/mod.rs"),
            func: "public_router",
        },
        // E-SIGNATURES (kanban t_f606caf8, Card 5): the console mount (session), the issued-key
        // `/api/v1` nest and the signer's anonymous door — ONE handler set, three rows.
        Nest {
            prefix: "/api/esign",
            src: include_str!("../esign/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/esign",
            src: include_str!("../esign/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/public/esign",
            src: include_str!("../esign/mod.rs"),
            func: "public_router",
        },
        // INVOICES AND PAYMENT LINKS (kanban t_b921e0e6, Card 6): the console mount, the issued-key
        // `/api/v1` nest, the customer's invoice door and the payment-link checkout door.
        Nest {
            prefix: "/api/invoices",
            src: include_str!("../invoices/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/invoices",
            src: include_str!("../invoices/mod.rs"),
            func: "routes",
        },
        // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the issued-key nest and
        // the customer's anonymous arms (its console nest and the page are left out — no allowlist
        // names them, and a session-only surface is guarded by default).
        Nest {
            prefix: "/api/v1/subscriptions",
            src: include_str!("../subscriptions/mod.rs"),
            func: "routes",
        },
        // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the issued-key nest (its
        // console nest is left out — no allowlist names it, and a session-only surface is guarded by
        // default). No anonymous arm: the reminders are sent by the scheduler, never by a visitor.
        Nest {
            prefix: "/api/v1/sponsorships",
            src: include_str!("../sponsorships/mod.rs"),
            func: "routes",
        },
        // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the issued-key nest (its console nest
        // is left out — no allowlist names it, and a session-only surface is guarded by default). No
        // anonymous arm: a bid record is never public.
        Nest {
            prefix: "/api/v1/bids",
            src: include_str!("../bids/mod.rs"),
            func: "routes",
        },
        // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): the issued-key nest. No anonymous
        // arm — the library carries no customer data, but an install names an account.
        Nest {
            prefix: "/api/v1/playbook-library",
            src: include_str!("../playbook_library/mod.rs"),
            func: "routes",
        },
        // THE DISPATCH ARM (kanban t_e5e36ed6): merged into the `/api/v1` guarded router, so its
        // ten paths share that prefix and the one key-or-session middleware. No anonymous arm — a
        // job names a customer — and no console nest yet, so nothing else is counted here.
        Nest {
            prefix: "/api/v1",
            src: include_str!("../dispatch/mod.rs"),
            func: "routes",
        },
        // The dispatch switch: its own `/dispatch/settings` nest under the issued-key surface.
        Nest {
            prefix: "/api/v1/dispatch",
            src: include_str!("../dispatch/mod.rs"),
            func: "settings_router",
        },
        // The console mount of the same handlers — the owner's dispatch board and its switch.
        Nest {
            prefix: "/api/dispatch",
            src: include_str!("../dispatch/mod.rs"),
            func: "router",
        },
        // THE TRASH (David 2026-12-31): list what was deleted and put one back. Console only.
        Nest {
            prefix: "/api/trash",
            src: include_str!("../trash/mod.rs"),
            func: "router",
        },
        // The subcontractor's portal: token-scoped public paths, header credential.
        Nest {
            prefix: "/api/public/dispatch/portal",
            src: include_str!("../dispatch/mod.rs"),
            func: "public_router",
        },
        // The customer's sign-off: the answer that releases or holds the payout.
        Nest {
            prefix: "/api/public/dispatch/signoff",
            src: include_str!("../dispatch/mod.rs"),
            func: "signoff_router",
        },
        Nest {
            prefix: "/api/public/subscriptions",
            src: include_str!("../subscriptions/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/public/invoices",
            src: include_str!("../invoices/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/public/pay-links",
            src: include_str!("../invoices/mod.rs"),
            func: "pay_links_public_router",
        },
        // The affiliate's own statement (kanban t_7ed58583, Card 6E): one anonymous read behind the
        // unguessable portal token.
        Nest {
            prefix: "/api/public/affiliates",
            src: include_str!("../invoices/mod.rs"),
            func: "affiliates_public_router",
        },
        // The buyer's delivery arms (kanban t_134285b1, Card 6F): the receipt + downloads JSON and
        // the "Resend my receipt" button, behind the per-purchase code.
        Nest {
            prefix: "/api/public/deliveries",
            src: include_str!("../invoices/mod.rs"),
            func: "deliveries_public_router",
        },
        // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9): the console mount (session) and
        // the issued-key `/api/v1` nest — ONE handler set, two rows.
        // AUDIT GAPS 2.11 AND 12.8: presence, and milestones on both credential surfaces plus the
        // customer's own pages.
        Nest {
            prefix: "/api/presence",
            src: include_str!("../presence/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/milestones",
            src: include_str!("../milestones/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/milestones",
            src: include_str!("../milestones/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/public/milestones",
            src: include_str!("../milestones/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/win-back",
            src: include_str!("../win_back/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/win-back",
            src: include_str!("../win_back/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/ai",
            src: include_str!("../ai/mod.rs"),
            func: "router",
        },
        // THE ACTION AGENT. It is censused like every other module, because an action that changes a
        // customer's record must not be able to arrive on a route the count does not know about.
        Nest {
            prefix: "/api/agent",
            src: include_str!("../agent/mod.rs"),
            func: "router",
        },
        // THE AGENT DOOR (kanban t_d618cd47). It shares the action agent's prefix — main.rs merges the
        // two routers into ONE nest — so it is listed as its own row: the census reads route literals
        // out of each module's own `router`, and a merged half the table cannot see is a keyed write
        // surface nobody counted. Every leaf here is on API_KEY_ROUTES.
        Nest {
            prefix: "/api/agent",
            src: include_str!("../agent_api/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/campaigns",
            src: include_str!("../campaigns/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/billing",
            src: include_str!("../billing/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/audit",
            src: include_str!("../audit/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/events",
            src: include_str!("../events/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/comms",
            src: include_str!("../communications/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/native",
            src: include_str!("../native_apps/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/webhook",
            src: include_str!("../webhook/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/dashboard",
            src: include_str!("../dashboard/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/agency",
            src: include_str!("../agency/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/portfolio",
            src: include_str!("../portfolio/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/bookings",
            src: include_str!("../bookings/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/bookings/internal",
            src: include_str!("../bookings/mod.rs"),
            func: "internal_router",
        },
        Nest {
            prefix: "/api/internal/bookings",
            src: include_str!("../bookings/mod.rs"),
            func: "internal_router",
        },
        Nest {
            prefix: "/api/round-robin",
            src: include_str!("../round_robin/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/inbound",
            src: include_str!("../inbound/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/admin",
            src: include_str!("../admin_actions/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/admin/test-rows",
            src: include_str!("../test_rows/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/checklists",
            src: include_str!("../checklists/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/monitoring",
            src: include_str!("../monitoring/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/notifications",
            src: include_str!("../notifications/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/telnyx",
            src: include_str!("../telnyx/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/webhooks",
            src: include_str!("../webhooks/cross_app_tag_sync.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/google-calendar",
            src: include_str!("../google_calendar/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/automation",
            src: include_str!("../automation/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/tracked-links",
            src: include_str!("../tracked_links/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/incentiveswift",
            src: include_str!("../incentiveswift/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/industries",
            src: include_str!("../industries/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/email-templates",
            src: include_str!("../email_templates.rs"),
            func: "router",
        },
        // The booking engine mounts through `nest_service` (its routers carry their own middleware and
        // state), so its routes were invisible to this census — which is how "/api/public/booking/c/:slug"
        // came to sit on the public allowlist with nothing behind it as far as the extractor could see.
        // Listing them here keeps the allowlist checkable: the spelling in the list must match the
        // spelling in the router, and the customer-facing booking pages really are public.
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/kb.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/canned.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/reports.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/attachments.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/generate.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/helpdesk",
            src: include_str!("../helpdesk/learn.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/booking",
            src: include_str!("../booking/mod.rs"),
            func: "admin_router",
        },
        Nest {
            prefix: "/api/public/booking",
            src: include_str!("../booking/mod.rs"),
            func: "public_router",
        },
        // The booking page's Core-Swift account doors (kanban t_dc73741d) — its own router module,
        // mounted as its own nest beside the public booking nest.
        Nest {
            prefix: "/api/public/booking/account",
            src: include_str!("../booking/account.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api",
            src: include_str!("../tickets/mod.rs"),
            func: "router",
        },
        // Plan / upgrade requests (kanban t_42872c18): the operator queue and the signed-in customer
        // door. TWO mounts, one module — the census must see both, because the credential boundary
        // sees a request to either. Both are private by default (on no allowlist).
        Nest {
            prefix: "/api/v1/plan-requests",
            src: include_str!("../plan_requests/mod.rs"),
            func: "customer_router",
        },
        Nest {
            prefix: "/api/v1/admin/plan-requests",
            src: include_str!("../plan_requests/mod.rs"),
            func: "admin_router",
        },
        Nest {
            prefix: "/api/widgets",
            src: include_str!("../support_widgets.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/private-email",
            src: include_str!("../private_email/mod.rs"),
            func: "router",
        },
        // The SendGrid inbound receiver. A nest of a NAMED router on purpose: while it was an
        // inline `Router::new()` at the mount this table could not see it, so the route count
        // drifted and the allowlist entry below named a path the extractor never produced
        // (kanban t_f75da95f).
        Nest {
            prefix: "/api/v1/webhooks/sendgrid",
            src: include_str!("../private_email/webhook_handler.rs"),
            func: "sendgrid_router",
        },
        // Workspaces. Mounted by main.rs since c130701 but absent from this table, which is why the
        // extractor resolved four mounts fewer than `scripts/route-census.py` did for months — the
        // gap the census paragraph above twice recorded as "the extractor cannot see four mounts".
        Nest {
            prefix: "/api/workspaces",
            src: include_str!("../workspaces/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/track",
            src: include_str!("../tracked_links/mod.rs"),
            func: "public_router",
        },
        Nest {
            prefix: "/api/public/bookings",
            src: include_str!("../bookings/mod.rs"),
            func: "public_router",
        },
        // THE SEQUENCE EVENT INBOX (2026-12-09): `main.rs` has nested both halves since the template
        // library shipped, but neither was in this table — so the census could not see the three
        // ANONYMOUS arms (`/snippet`, `/snippet.js`, `/native`) it names in `PUBLIC_ROUTES`, and
        // `every_allowlist_entry_names_a_mounted_route` went red against a CORRECTLY mounted router.
        // Two rows, one module: the session router and the capture router (its own CORS + limiter).
        // A mount this table cannot see is a surface nobody reviews.
        Nest {
            prefix: "/api/sequence-events",
            src: include_str!("../sequence_events/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/public/sequence-events",
            src: include_str!("../sequence_events/mod.rs"),
            func: "public_router",
        },
        // THE `/api/v1` PRODUCT SURFACE (kanban t_21b29b36, 2026-12-09): `main.rs` nests
        // `api_v1::router` at `/api/v1` and that router nests FIVE module routers, but the census
        // only parses `.route(` literals, so a `.nest(` inside it is invisible. The consequence was
        // concrete: `API_KEY_ROUTES`/`READ_ONLY_KEY_ROUTES` name `/api/v1/templates`,
        // `/api/v1/playbooks` and `/api/v1/sequence-events`, and
        // `every_allowlist_entry_names_a_mounted_route` went red against a correctly mounted router.
        // One row per sub-mount, `routes()` being the function that carries the leaves.
        // (`/api/v1/tags` and `/api/v1/analytics` were listed a SECOND time here as well as above —
        // the same mount counted twice, which made the pinned total read higher than the mounts that
        // exist. kanban t_30a87823: `no_nest_row_is_listed_twice` now refuses that.)
        // PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the gallery handlers mounted a second
        // time at /api/v1/products so an issued key reaches the same surface the console calls.
        Nest {
            prefix: "/api/v1/products",
            src: include_str!("../products/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/templates",
            src: include_str!("../templates/handlers.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/playbooks",
            src: include_str!("../playbooks/mod.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/v1/sequence-events",
            src: include_str!("../sequence_events/mod.rs"),
            func: "routes",
        },
        // The hosted calendar address (kanban t_8457bfef). One module, two mounts: the console's own
        // address settings and the public page/book pair the hosted address serves.
        Nest {
            prefix: "/api/calendar-host",
            src: include_str!("../calendar_host/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/public/calendar",
            src: include_str!("../calendar_host/mod.rs"),
            func: "public_router",
        },
        // The email-compliance surface (2026-11-19). The opt-out arms are merged at the ROOT, so
        // their prefix is empty and the census reads their FULL paths — which is the point: an
        // anonymous route that the census cannot see is an anonymous route nobody reviews.
        Nest {
            prefix: "/api/mail-compliance",
            src: include_str!("../mail_compliance/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "",
            src: include_str!("../mail_compliance/mod.rs"),
            func: "public_router",
        },
        // The public newsletter subscribe door (kanban t_b6748c6a): one nested router with the
        // four anonymous JSON arms; its hosted page is a root-level route in `main.rs`.
        Nest {
            prefix: "/api/public/newsletter",
            src: include_str!("../newsletter_public.rs"),
            func: "public_router",
        },
        // Custom Objects (migration 204): the REST surface and, separately, the MCP door. Two rows
        // because they are two nests — `main.rs` mounts `/api/objects` and `/api/mcp`, and each
        // router's own literals are read from its own file.
        Nest {
            prefix: "/api/objects",
            src: include_str!("../custom_objects/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/mcp",
            src: include_str!("../custom_objects/mcp.rs"),
            func: "router",
        },
        // Where an owner's own addresses send a visitor (kanban t_856aaef9, shipped in cb7e3ca). The
        // mount was invisible to this table, so the census could not see a surface that the customer
        // reaches: the three arms are the owner's own address list (GET), the save (PUT) and the remove
        // (DELETE by host). Session-only — the router attaches `auth_middleware` itself and is on no
        // allowlist, so a stranger and an issued key are both refused.
        Nest {
            prefix: "/api/domain-redirects",
            src: include_str!("../domain_redirects/mod.rs"),
            func: "router",
        },
        // THE CLIENT PORTAL (kanban t_adec685a). Two routers, mounted at the ROOT with their paths
        // already absolute, so the prefix here is empty: the client's page and `/api/portal/**` (host
        // resolved, grant-authenticated) and the team's `/api/portal-admin/**` (session-authenticated).
        // Listed as a Nest for the same reason as the row above: a mount this table cannot see is a
        // surface nobody reviews, and the client portal is a door onto customer documents.
        Nest {
            prefix: "",
            src: include_str!("../client_portal/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "",
            src: include_str!("../client_portal/mod.rs"),
            func: "admin_router",
        },
        // CardDAV (kanban t_c335f8fa). Two rows because there are two mounts and two credential
        // shapes: the DAV tree itself (root-level, HTTP Basic with an app password, `src/dav/mod.rs`
        // `router`) and the console's Profile → App passwords surface (`/api/dav`, a session door,
        // `console_router`). The first row is merged at the ROOT by `main.rs`, so its prefix is
        // empty and the census reads its full `/dav…` paths — a mount this table cannot see is a
        // surface nobody reviews, and this one is a credential-minting door.
        Nest {
            prefix: "",
            src: include_str!("../dav/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/dav",
            src: include_str!("../dav/mod.rs"),
            func: "console_router",
        },
        // kanban t_30a87823 (2026-12-30): THIRTEEN `.nest("..")` calls in `main.rs`'s `build_router`
        // had no row here, so the census counted NONE of their routes — the mounts were served, the
        // console called them, and `mounted_routes()` reported the console's call as a call to a
        // route that does not exist (measured: `/api/products` called 20 times, `/api/bids` 9,
        // `/api/playbooks` 9, `/api/signatures` 18, `/api/subscriptions` 11, `/api/templates` 9,
        // `/api/outbox` 5, `/api/sponsorships` 5, `/api/cadence` 2, `/api/csv`-style helpers …).
        // `every_nest_main_rs_makes_has_a_row_in_the_table` below now fails when a mount is added to
        // main.rs without a row, which is the guard that would have caught these.
        Nest {
            prefix: "/api/products",
            src: include_str!("../products/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/app-cards",
            src: include_str!("../app_cards.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/templates",
            src: include_str!("../templates/handlers.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/playbooks",
            src: include_str!("../playbooks/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/v1/admin/training",
            src: include_str!("../training/admin.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/consent",
            src: include_str!("../consent_api/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/cadence",
            src: include_str!("../cadence/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/subscriptions",
            src: include_str!("../subscriptions/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/sponsorships",
            src: include_str!("../sponsorships/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/bids",
            src: include_str!("../bids/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/playbook-library",
            src: include_str!("../playbook_library/mod.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/business-profile",
            src: include_str!("../business_profile.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/signatures",
            src: include_str!("../signatures.rs"),
            func: "router",
        },
        Nest {
            prefix: "/api/outbox",
            src: include_str!("../outbox/mod.rs"),
            func: "router",
        },
        // The signed link a tracked link answers on (`/t/:token`), nested by main.rs at /t.
        Nest {
            prefix: "/t",
            src: include_str!("../tracked_links/mod.rs"),
            func: "signed_router",
        },
        // CARD 21 — the calendar add-on (coreswift-calendar-options) is VENDORED in the crate and
        // main.rs mounts it with ONE `nest_service("/api", ...)` that merges four of the crate's
        // routers (owner, /v1 API, iCal feed, MCP). The census follows each router's own file, so
        // every path the console or the docs name is visible to the route census.
        Nest {
            prefix: "/api",
            src: include_str!("../../crates/coreswift-calendar-options/src/api/owner.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api",
            src: include_str!("../../crates/coreswift-calendar-options/src/api/public.rs"),
            func: "api_routes",
        },
        Nest {
            prefix: "/api",
            src: include_str!("../../crates/coreswift-calendar-options/src/api/public.rs"),
            func: "feed_routes",
        },
        Nest {
            prefix: "/api",
            src: include_str!("../../crates/coreswift-calendar-options/src/api/mcp.rs"),
            func: "routes",
        },
        Nest {
            prefix: "/api/public/calendar-options",
            src: include_str!("../../crates/coreswift-calendar-options/src/api/public.rs"),
            func: "widget_routes",
        },
    ];

    /// A `.nest("..")` in `main.rs` with no row in NESTS is a mount `mounted_routes()` cannot see:
    /// its routes are served and the census counts them nowhere, so a console call to one reads as a
    /// call to a route that does not exist. Measured 2026-12-30 (kanban t_30a87823): thirteen mounts
    /// (`/api/products`, `/api/bids`, `/api/subscriptions`, `/api/sponsorships`, `/api/templates`,
    /// `/api/playbooks`, `/api/cadence`, `/api/outbox`, `/api/signatures`, `/api/business-profile`,
    /// `/api/app-cards`, `/api/v1/admin/training`, `/t`) were live and absent from the table. This
    /// pins the CLASS so it cannot recur.
    #[test]
    fn every_nest_main_rs_makes_has_a_row_in_the_table() {
        const MAIN: &str = include_str!("../main.rs");
        let start = MAIN
            .find("pub fn build_router(state: AppState) -> Router {")
            .expect("the mount table moved again: point this test at it");
        let end = MAIN
            .find(".with_state(state.clone());")
            .expect("the mount table's end marker moved")
            .max(start);
        let mut missing: Vec<String> = Vec::new();
        for part in MAIN[start..end].split(".nest(").skip(1) {
            let rest = part.trim_start();
            if !rest.starts_with('"') {
                continue;
            }
            let close = match rest[1..].find('"') {
                Some(i) => i + 1,
                None => continue,
            };
            let prefix = &rest[1..close];
            if !NESTS.iter().any(|n| n.prefix == prefix) {
                missing.push(prefix.to_string());
            }
        }
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "main.rs nests {missing:?} with no NESTS row — mounted_routes() cannot see them, so the \
             census counts the console's call to them as a call to a missing route. Add the row."
        );
    }

    /// The same mount listed twice counts the same routes twice: the pinned total then reads higher
    /// than the mounts that exist and a route the table has never reviewed hides in the noise
    /// (measured 2026-12-30, kanban t_30a87823: `/api/v1/tags` and `/api/v1/analytics` each had two
    /// identical rows).
    #[test]
    fn no_nest_row_is_listed_twice() {
        // (prefix, src, func): SEVERAL distinct routers legitimately share one prefix — six
        // different modules merge at `/api/helpdesk`, four at the root — so only a row identical in
        // all three fields is the same mount counted twice.
        let mut rows: Vec<(&str, &str, &str)> =
            NESTS.iter().map(|n| (n.prefix, n.src, n.func)).collect();
        rows.sort();
        let before = rows.len();
        rows.dedup();
        assert_eq!(
            before,
            rows.len(),
            "a (prefix, src, func) row is listed twice in NESTS — delete the duplicate row"
        );
    }

    /// The body of `fn <func>`, assuming rustfmt puts the closing brace at column 0.
    fn fn_body(src: &'static str, func: &str) -> &'static str {
        let needle_a = format!("\nfn {func}(");
        let needle_b = format!("\npub fn {func}(");
        let start = match src.find(&needle_a).or_else(|| src.find(&needle_b)) {
            Some(i) => i,
            None => return "",
        };
        let open = match src[start..].find('{') {
            Some(i) => start + i,
            None => return "",
        };
        match src[open..].find("\n}") {
            Some(i) => &src[open..open + i],
            None => &src[open..],
        }
    }

    /// Every `.route("path"` literal in `text`, in source order, with a nested router's own `/`
    /// route normalised to the nest prefix itself (verified live 2026-10-06: `/api/contacts`
    /// answers 401 and `/api/contacts/` answers 404).
    fn route_literals(text: &'static str) -> Vec<&'static str> {
        let bytes = text.as_bytes();
        let needle = b".route(";
        let mut out = Vec::new();
        let mut i = 0usize;
        while i + needle.len() <= bytes.len() {
            if &bytes[i..i + needle.len()] == needle {
                let mut j = i + needle.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let mut k = j;
                if j < bytes.len() && bytes[j] == b'"' {
                    k = j + 1;
                    while k < bytes.len() && bytes[k] != b'"' {
                        k += 1;
                    }
                    out.push(&text[j + 1..k]);
                }
                i = if k > i { k } else { i + 1 };
            } else {
                i += 1;
            }
        }
        out
    }

    /// The mounts `main.rs` makes itself, inside its own `Router::new()` build. They are read from
    /// the same block the nest map above was read from, so a route added there moves the census too.
    fn main_own_routes() -> Vec<String> {
        const MAIN: &str = include_str!("../main.rs");
        // kanban t_6b91f406: the mount table moved out of `main()` into `build_router(state)` so a
        // deploy can construct the graph without serving (`crm-swift check-routes`). The census
        // reads the SAME block from its new home. A missing marker is a BROKEN extractor, not an
        // empty file: `.expect` fails the census instead of quietly counting the whole source.
        let start = MAIN
            .find("pub fn build_router(state: AppState) -> Router {")
            .expect("the mount table moved again: point main_own_routes at it (kanban t_6b91f406)");
        // The marker is the `.with_state(...)` that closes the one Router::new() chain. Card 22
        // (canvas, d869fd0) made it `.with_state(state.clone());` and then nested the canvas router
        // with `app.nest(...)` statements AFTER it — those mounts build their routers in a crate
        // (canvas_host.rs), so they carry no `.route("...")` literal for this census to read, and
        // this arm has been dead since. Read the chain up to the `;` that ends it.
        let end = MAIN
            .find(".with_state(state.clone());")
            .expect("the mount table's end marker moved: point main_own_routes at it (kanban t_6b91f406)")
            .max(start);
        route_literals(&MAIN[start..end])
            .into_iter()
            .map(|p| {
                if p == "/" {
                    String::new()
                } else {
                    p.to_string()
                }
            })
            .collect()
    }

    /// MAINTENANCE TOOL: dumps the authoritative mounted route set to /tmp/mounted-routes.txt so the
    /// parity census (does every route have a screen and an MCP/API door?) can be measured against the
    /// SAME list the pinned count uses, instead of a regex over source that sees a fraction of it.
    #[test]
    fn dump_mounted_routes() {
        let mut out = mounted_routes();
        out.sort();
        out.dedup();
        std::fs::write("/tmp/mounted-routes.txt", out.join("\n")).ok();
    }

    /// The whole mounted route set: main.rs's own mounts plus every nest target's.
    fn mounted_routes() -> Vec<String> {
        let mut out = main_own_routes();
        for n in NESTS {
            let mut seen: Vec<String> = Vec::new();
            for path in nest_literals(n.src, n.func, &mut seen) {
                let leaf = if path == "/" { "" } else { path };
                out.push(format!("{}{}", n.prefix, leaf));
            }
        }
        out
    }

    /// A CONSOLE builder that delegates — `pub fn router(state) { routes().layer(..) }` — holds no
    /// `.route("..")` literal of its own, so reading only its own body counted its mount as
    /// mounted-by-nothing. Measured 2026-12-30 (kanban t_30a87823): 63 console-alias paths (for
    /// example `/api/products`, `/api/invoices`, `/api/bids`) were live in the served console and
    /// absent from `mounted_routes()`, which is the opposite of a dead route — it is a route the
    /// census could not SEE. Follow a call to a builder defined in the same source file (depth
    /// capped, cycle safe) and take its literals.
    fn nest_literals(src: &'static str, func: &str, seen: &mut Vec<String>) -> Vec<&'static str> {
        if seen.iter().any(|s| s == func) || seen.len() > 6 {
            return Vec::new();
        }
        seen.push(func.to_string());
        let body = fn_body(src, func);
        let direct = route_literals(body);
        let out = if !direct.is_empty() {
            direct
        } else {
            let mut found: Vec<&'static str> = Vec::new();
            let bytes = body.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_alphabetic() || c == b'_' {
                    let start = i;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    let name = &body[start..i];
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let defined = src.contains(&format!("\nfn {name}("))
                        || src.contains(&format!("\npub fn {name}("));
                    if j < bytes.len() && bytes[j] == b'(' && name != func && defined {
                        found.extend(nest_literals(src, name, seen));
                    }
                    continue;
                }
                i += 1;
            }
            found
        };
        seen.pop();
        out
    }

    /// A route on the WRONG list is anonymous in the docs and private in production, and nothing
    /// else catches it: the mounted-route census passes either way and `cargo check` never looks.
    /// Measured 2026-11-19: the opt-out and the provider's event receiver were appended to
    /// `API_KEY_ROUTES` by mistake and answered 401 "Authentication required" on the live box while
    /// the code read as if they were open. This pins the CLASS.
    #[test]
    fn anonymous_surfaces_are_never_filed_as_key_or_internal_routes() {
        for entry in API_KEY_ROUTES
            .iter()
            .chain(INTERNAL_ROUTES.iter())
            .chain(DUAL_CREDENTIAL_ROUTES.iter())
        {
            // `/public/` and `/unsubscribe` are customer-facing by definition: the person has no
            // session. (`/webhooks/` alone is NOT the signal — `/api/v1/webhooks/cross-app/tag-sync`
            // is a sibling-app push that legitimately carries an issued API key, so the provider
            // receiver is pinned by name in the test below instead.)
            assert!(
                !entry.contains("/public/") && !entry.contains("/unsubscribe"),
                "{entry:?} is an anonymous surface filed on a credential list — it will answer 401 \
                 while the docs say open"
            );
        }
    }

    /// The self-authenticating exemption is a NAMED, SHORT list — each entry resolves its own
    /// credential and must never be listed as anonymous, and must stay on the key list. A door that
    /// resolves its own credential would otherwise either be skipped by the boundary while claiming
    /// to be public (`/api/mcp` would then read as "open" in the census), or lose its own 401 to the
    /// middleware's generic body. Two doors today: the MCP endpoint, and the sibling-app provisioning
    /// receiver (migration 293 — it authenticates with the INTERNAL_SYNC_KEY it is handed).
    #[test]
    fn the_self_authenticating_set_is_named_and_is_not_public() {
        assert_eq!(
            SELF_AUTHENTICATING_ROUTES,
            &[
                "/api/mcp",
                "/api/internal/provision",
                "/api/calendar-options/mcp"
            ]
        );
        assert!(is_self_authenticating("/api/calendar-options/mcp"));
        assert!(API_KEY_ROUTES.contains(&"/api/calendar-options/mcp"));
        assert!(is_self_authenticating("/api/mcp"));
        assert!(!is_self_authenticating("/api/mcp/x"));
        assert!(!is_self_authenticating("/api/objects"));
        assert!(
            !PUBLIC_ROUTES.contains(&"/api/mcp"),
            "/api/mcp authenticates every call; it must never be filed as an anonymous surface"
        );
        assert!(
            API_KEY_ROUTES.contains(&"/api/mcp"),
            "/api/mcp is a keyed surface and the census must keep saying so"
        );
    }

    /// The two arms a stranger or a provider must reach with NO credential: the one-click opt-out
    /// (RFC 8058) and the provider's event receiver. Their credential is the signed token / the HMAC
    /// signature, never a bearer.
    #[test]
    fn the_optout_and_the_provider_receiver_are_public() {
        assert!(super::is_public_route("/api/public/unsubscribe/abc.def"));
        assert!(super::is_public_route("/api/webhooks/mailgun/events"));
        assert!(!super::is_api_key_route("/api/public/unsubscribe/abc.def"));
        assert!(!super::is_internal_route("/api/webhooks/mailgun/events"));
    }

    #[test]
    fn every_allowlist_entry_names_a_mounted_route() {
        let mounted = mounted_routes();
        assert!(
            mounted.len() > 250,
            "route census found only {} routes — the extractor is broken, not the allowlist",
            mounted.len()
        );
        for entry in PUBLIC_ROUTES
            .iter()
            .chain(INTERNAL_ROUTES.iter())
            .chain(API_KEY_ROUTES.iter())
            .chain(DUAL_CREDENTIAL_ROUTES.iter())
        {
            assert!(
                mounted.iter().any(|m| m == entry),
                "{entry:?} is not a mounted route (the router's own spelling must match exactly)"
            );
        }
        // The read-only allowlist is a SUBSET of the issued-key surface: an entry that is not on
        // API_KEY_ROUTES would be a rule nothing can ever reach (the boundary only applies it
        // there), and an entry that is not mounted would never match a real request.
        for (method, entry) in READ_ONLY_KEY_ROUTES {
            assert_eq!(*method, "GET", "{entry} rides a non-GET method");
            assert!(
                API_KEY_ROUTES.iter().any(|r| r == entry),
                "{entry:?} is read-only-allowed but is not on the issued-key surface"
            );
            assert!(
                mounted.iter().any(|m| m == entry),
                "{entry:?} is read-only-allowed but is not a mounted route"
            );
        }
    }

    #[test]
    fn neither_list_has_duplicates() {
        for (name, list) in [
            ("PUBLIC_ROUTES", PUBLIC_ROUTES),
            ("INTERNAL_ROUTES", INTERNAL_ROUTES),
            ("API_KEY_ROUTES", API_KEY_ROUTES),
            ("DUAL_CREDENTIAL_ROUTES", DUAL_CREDENTIAL_ROUTES),
        ] {
            let mut sorted: Vec<&str> = list.to_vec();
            sorted.sort_unstable();
            let before = sorted.len();
            sorted.dedup();
            assert_eq!(before, sorted.len(), "duplicate entry in {name}");
        }
    }

    #[test]
    fn the_three_lists_are_disjoint() {
        for p in PUBLIC_ROUTES {
            assert!(
                is_guarded_path(p),
                "{p} is on the public list but outside the boundary"
            );
            assert!(!is_internal_route(p), "{p} is public AND internal");
            assert!(!is_api_key_route(p), "{p} is public AND an API-key route");
            assert!(
                !is_dual_credential_route(p),
                "{p} is public AND a dual-credential route"
            );
        }
        for p in INTERNAL_ROUTES {
            assert!(
                is_guarded_path(p),
                "{p} is internal but outside the boundary"
            );
            assert!(
                !is_public_route(p),
                "{p} is internal but answers a public template"
            );
            assert!(!is_api_key_route(p), "{p} is internal AND an API-key route");
            assert!(
                !is_dual_credential_route(p),
                "{p} is internal AND a dual-credential route (it belongs on ONE list)"
            );
        }
        for p in API_KEY_ROUTES {
            assert!(is_guarded_path(p));
            assert!(!is_public_route(p));
            assert!(!is_internal_route(p));
            assert!(
                !is_dual_credential_route(p),
                "{p} is an API-key route AND a dual-credential route"
            );
        }
        // A dual door is private either way: it is inside the boundary and never anonymous.
        for p in DUAL_CREDENTIAL_ROUTES {
            assert!(is_guarded_path(p), "{p} is dual but outside the boundary");
            assert!(!is_public_route(p), "{p} is dual AND public");
            assert!(!is_internal_route(p), "{p} is dual AND internal");
            assert!(!is_api_key_route(p), "{p} is dual AND an API-key route");
        }
    }

    /// Tenant data surfaces and the operator prefix must stay private. These are the routes whose
    /// exposure to an anonymous caller is the whole reason a credential boundary exists, so they
    /// get an explicit negative control rather than relying on the absence of an allowlist entry.
    #[test]
    fn tenant_and_operator_surfaces_are_not_public() {
        for p in [
            "/api/contacts",
            "/api/contacts/0a1b2c3d",
            // Account matching reads and writes nothing but the caller's OWN tenant, but it is a
            // tenant data surface all the same: an anonymous caller must be refused at the boundary
            // (it is on no allowlist) and the module's own plan gate must answer, not this list.
            "/api/account-match/resolve",
            "/api/account-match/duplicates",
            // The merge arm writes a customer's contact records, so it is the one that must never be
            // reachable anonymously; its log is a read of the same tenant's merge history.
            "/api/account-match/merge",
            "/api/account-match/merges",
            "/api/companies",
            "/api/pipelines",
            "/api/deals",
            "/api/tags",
            "/api/lists",
            "/api/campaigns",
            "/api/dashboard/stats",
            "/api/analytics/contacts",
            "/api/portfolio/companies",
            "/api/portfolio/internal",
            "/api/native/apps",
            "/api/private-email/boxes",
            "/api/provider-keys",
            "/api/personal-api-keys",
            "/api/account/settings",
            // The profile surface is tenant data: the READ (GET /api/profile) and the writes must
            // stay private. The picture's anonymous READ is the deliberate exception above, and a
            // bodiless sibling of it (`/api/avatars`) or a deeper path is NOT swept in with it.
            "/api/profile",
            "/api/profile/password",
            "/api/profile/avatar",
            "/api/avatars",
            "/api/avatars/canary-user/extra",
            "/api/auth/me",
            "/api/auth/invites",
            "/api/auth/me/usage",
            "/api/widgets",
            "/api/widgets/inboxes",
            // the operator surface
            "/api/admin",
            "/api/admin/tenants",
            "/api/admin/impersonate",
            "/api/admin/site",
            "/api/admin/email-config/test",
            "/api/admin/plans/free/features",
            // internal, but reached with the shared key and never anonymously
            "/api/internal/contacts",
            "/api/internal/tags/list",
            "/api/v1/internal/tag-provision",
            "/api/portfolio/internal",
            // a NEW route under a previously-bypassed prefix must be private, not a bypass
            "/api/internal/something-new",
            "/api/internal/tags/new",
            "/api/v1/internal/whatever",
            // The widget surface is public on `/s/...` ONLY — and that is a SERVED surface, outside
            // this boundary (see the test below). Its `/api/widgets/**` spelling, single or doubled
            // prefix, must stay refused here (kanban t_f6bb2958).
            "/api/widgets/acme/support/embed.js",
            "/api/widgets/acme/support/submit",
            "/api/widgets/widgets/acme/support/embed.js",
            "/api/widgets/widgets/acme/support/submit",
            // a NEW sibling of an allowlisted prefix must not be swept in by a string prefix
            "/api/public/bookings/public/slots/available",
            "/api/auth/register/confirm",
            // the issued-API-key surface is not anonymous
            "/api/external/lists",
            "/api/external/contacts",
        ] {
            assert!(!is_public_route(p), "{p} must be private by default");
        }
    }

    /// The other side: the surfaces the app's own signup flow, an anonymous visitor and the
    /// webhook senders need must stay reachable with no credential. A blanket gate is the failure
    /// mode this list exists to stop — it would take down signup, the public booking page, the
    /// support portal, the widget and every inbound receiver at once.
    #[test]
    fn public_surfaces_stay_public() {
        for p in [
            "/api/health",
            "/api/ready",
            "/api/admin/health",
            "/api/auth/register",
            "/api/auth/login",
            "/api/auth/refresh",
            "/api/auth/forgot-password",
            "/api/auth/reset-password",
            "/api/v1/auth/register",
            "/api/v1/auth/login",
            "/api/v1/auth/refresh",
            "/api/v1/auth/forgot-password",
            "/api/v1/auth/reset-password",
            "/api/v1/auth/email-change/confirm",
            "/api/available-providers",
            "/api/industries/available",
            "/api/public/bookings/public/checkout",
            "/api/public/bookings/public/slots/available/canary-tenant",
            "/api/public/bookings/public/slots/questions",
            "/api/public/contact",
            "/api/public/support-request",
            "/api/public/plan-request",
            "/api/public/support-answer",
            "/api/branding/logo/canary-tenant",
            "/api/avatars/canary-user",
            "/api/webhook/abc123/create",
            "/api/v1/webhooks/mailgun/inbound",
            "/api/v1/webhooks/sendgrid/inbound/6f1c2d3e4b5a69788796a5b4c3d2e1f0",
            "/api/google-calendar/webhook",
            "/api/google-calendar/oauth-callback",
            "/api/telnyx/webhook",
            "/api/telnyx/sms-webhook",
            "/inbound/abc/contact-sync",
            "/inbound/v3/abc/contact-sync",
        ] {
            assert!(is_public_route(p), "{p} must stay reachable anonymously");
            assert!(
                is_guarded_path(p),
                "{p} must be inside the boundary so it is a named decision"
            );
        }
    }

    /// The internal surface is reachable ONLY with the shared key, so it must never be on the
    /// public list, and its templates must be matched exactly.
    #[test]
    fn internal_routes_are_named_and_not_public() {
        for p in [
            "/api/v1/internal/contact-lookup",
            "/api/internal/contacts",
            "/api/internal/tags/list",
            "/api/internal/bookings/calendars",
            "/api/bookings/internal/calendars",
            "/api/portfolio/internal",
            "/api/v1/internal/tag-provision",
            "/api/v1/webhooks/cross-app/tag-sync",
            "/api/messages/webhook",
        ] {
            assert!(is_internal_route(p), "{p} must be an internal route");
            assert!(!is_public_route(p), "{p} must not be anonymous");
        }
        // ...but a sibling under the prefix that nobody named is an ordinary private route.
        assert!(!is_internal_route("/api/internal/tags/nope"));
        assert!(!is_internal_route("/api/internal/contacts/extra"));
        assert!(!is_internal_route("/api/internal"));
        assert!(!is_public_route("/api/internal"));
        // and the old blanket bypass is provably gone
        assert!(!is_public_route("/api/internal/anything"));
        assert!(!is_public_route("/api/v1/internal/anything"));
    }

    /// Segment matching, not string prefixing — the defect class this module closes: a
    /// `starts_with` arm lets ANY sibling under an allowlisted prefix answer anonymously.
    #[test]
    fn matching_is_segment_exact() {
        assert!(matches_template(
            "/api/webhook/:token/:action",
            "/api/webhook/abc/create"
        ));
        assert!(!matches_template(
            "/api/webhook/:token/:action",
            "/api/webhook/abc/create/x"
        ));
        assert!(!matches_template(
            "/api/webhook/:token/:action",
            "/api/webhook/abc"
        ));
        assert!(matches_template(
            "/api/public/bookings/public/slots/available/:tenant_id",
            "/api/public/bookings/public/slots/available/canary-tenant"
        ));
        assert!(!matches_template(
            "/api/public/bookings/public/slots/available/:tenant_id",
            "/api/public/bookings/public/slots/available/canary-tenant/x"
        ));
        assert!(!matches_template("/api/health", "/api/healthz"));
        assert!(!matches_template("/api/health", "/api/health/extra"));
        assert!(matches_template("/api/health", "/api/health"));
        assert!(!matches_template(
            "/api/admin/health",
            "/api/adminstration/health"
        ));
        // a `:param` never matches an empty segment
        assert!(!matches_template(
            "/api/webhook/:token/:action",
            "/api/webhook//x"
        ));
        assert!(!matches_template(
            "/inbound/:key_prefix/:event_type",
            "/inbound//sync"
        ));
        // The agent door is the ONE trailing-wildcard template: it covers the console paths it forwards,
        // never the nest itself, never zero segments, and never a prefix that is not a segment boundary.
        assert!(matches_template("/api/agent/*rest", "/api/agent/contacts"));
        assert!(matches_template(
            "/api/agent/*rest",
            "/api/agent/booking/calendars/abc/slots/generate"
        ));
        assert!(!matches_template("/api/agent/*rest", "/api/agent"));
        assert!(!matches_template(
            "/api/agent/*rest",
            "/api/agentX/contacts"
        ));
    }

    /// The served surfaces are outside the boundary by construction. This pins the boundary itself
    /// so a change to `is_guarded_path` cannot silently pull the SPA, the tracked-link redirect, the
    /// customer support portal or the public embed widget into (or drop the API out of) the
    /// credential gate.
    #[test]
    fn served_surfaces_are_outside_the_boundary() {
        for p in [
            "/",
            "/index.html",
            "/track/abc123",
            "/s/canary-tenant/support",
            "/s/canary-tenant/support/",
            "/s/canary-tenant/support/login",
            "/s/canary-tenant/widget.js",
            "/s/canary-tenant/ticket",
            // The public embed widget (kanban t_f6bb2958). It is the URL `POST /api/widgets`
            // advertises and the one both nginx vhosts proxy, so it MUST be reachable with no
            // credential — and being a `/s/...` served surface is how that happens. No allowlist
            // entry exists for it on purpose: an entry would have to name a `/api/**` path, and the
            // only `/api/**` spelling of this surface is the non-canonical doubled one that was
            // retired.
            "/s/canary-tenant/widgets/support/embed.js",
            "/s/canary-tenant/widgets/support/submit",
        ] {
            assert!(
                !is_guarded_path(p),
                "{p} is a served surface, not a guarded path"
            );
            assert!(!is_public_route(p));
        }
        assert!(is_guarded_path("/api/health"));
        assert!(is_guarded_path("/api"));
        assert!(is_guarded_path("/inbound/x/y"));
        // a path that merely starts with the letters of a guarded prefix is NOT swept in
        assert!(!is_guarded_path("/apix/thing"));
        assert!(!is_guarded_path("/inboundx/y"));
    }

    /// The census shape the module docs quote. If a route is added or removed anywhere in the
    /// tree the documented numbers move, so the doc gets re-read — and the allowlist's coverage
    /// claim gets re-checked against the new mount.
    ///
    /// 2026-11-14: 424 → 451 → 454 mounted (412 → 439 → 442 on /api**). The first move made the
    /// booking routers visible; the second added the knowledge base (3 routes: list/create, get/update/
    /// delete, and the customer-facing search); the third added merge and split (+2), which live on the
    /// tickets router so they inherit its account scoping and its auth; the fourth added saved answers
    /// (+3: list/create, update/delete, and the render that fills an answer's placeholders); the fifth added
    /// the desk report (+1), which is a read that asks four questions of the ticket rows; the sixth added the
    /// attachments list (+1), which answers "which files came with this ticket?"; the seventh turned the
    /// knowledge base into a help centre (+5: two section routes, and the menu, one article and one vote a
    /// stranger can reach); the eighth added the draft generator (+1), which reads the account's own model key. Nothing was added to the tree: the
    /// booking engine's two routers (`.nest_service("/api/booking")` and `/api/public/booking`) joined
    /// `NESTS`, which is what made `"/api/public/booking/c/:slug"` checkable on the public allowlist at
    /// all. The instrument saw more routes because the product has more routes; the root-level count is
    /// unchanged at 12, which is the tell that no new surface was mounted outside /api**.
    ///
    /// +2 mounts / +2 paths (2026-11-20): the customer portal's emailed sign-in link — `/link` (mail one)
    /// and `/link/consume` (exchange it). Both are ROOT-level `/s/...` routes: that surface is OUTSIDE the
    /// credential boundary (like every other portal arm), which is why they are in no allowlist. 485
    /// mounted / 471 on /api** / 14 root-level.
    ///
    /// +6 mounts / +6 paths (2026-11-19): the email-compliance surface — 5 on
    /// `/api/mail-compliance` (the delivery evidence, the suppression list, its remove arm, and the
    /// two downloads) and 1 anonymous opt-out (`/api/public/unsubscribe/:token`, merged at the root
    /// and named in [`PUBLIC_ROUTES`] because the token in the path IS the credential). Every new
    /// path is on `/api**`, so the root-level count is unchanged at 12. +1 more for the provider's
    /// event stream (`/api/webhooks/mailgun/events`, signature-verified, anonymous).
    ///
    /// +32 mounts / +32 paths (2026-11-20): the DEAL WRITER (kanban t_2df68850) — 29 on
    /// `/api/deals` (the deal list/create, report, team, workspace currency, per-workspace custom
    /// field definitions, the configurable lost-reason list, stage automation hooks, and the
    /// per-deal detail/stage/status/notes/follow-ups/files arms) and 3 on `/api/external`
    /// (`POST /deals`, `PATCH /deals/:external_ref/stage`, `POST /deals/:external_ref/status` —
    /// the issued-key writer an outside system calls). Every new path is on `/api**`, so the
    /// root-level count is unchanged at 14. 517 mounted / 503 on /api**.
    /// +1 mount / +1 path (2026-11-24): the customer's own DATA ERASURE door
    /// (`POST /api/auth/erase-data`, kanban t_48b65042) — on `/api**`, so the root-level count is
    /// unchanged. 559 mounted / 545 on /api**.
    /// +1 mount / +1 path (2026-11-24): `DELETE /api/objects/:slug` — archiving a Custom Object
    /// (kanban t_933dd588 §6a) — on `/api**`, so the root-level count is unchanged.
    /// 560 mounted / 546 on /api**.
    ///
    /// +13 mounts / +13 paths (2026-11-25, kanban t_d618cd47): THE AGENT DOOR — the write surface an
    /// AI agent holding an issued `csk_…` key calls, each leaf wrapping the console handler it names:
    /// contacts (create, update), deals (create, update, move stage, add task), list members, tag
    /// assignment, the two calendar writers, the calendar's payment-key rotation, the resource's
    /// payment-checkout arm, and the address redirect — 13 leaves in all, measured from
    /// `agent_api::router`. It shares the action agent's `/api/agent` prefix: main.rs MERGES the two
    /// routers into one nest, and `NESTS` carries a row for each half, so the merged half is counted
    /// rather than invisible. Every leaf is on `/api**`, so the 14 root-level mounts are unchanged.
    /// 576 mounted / 562 on /api** — eight leaves moved this pin. Four of them are this lane's and are
    /// named here so the next reader can check them: `/api/contacts/custom-fields`,
    /// `/api/contacts/custom-fields/:id`, `/api/contacts/:id/fields` (the contact custom-field manager) and
    /// `/api/booking/bookings/:id/cancel` (the operator's cancel by booking id). The other four arrived from
    /// the booking sponsor work and other lanes before this census; the test's own walk is what counts them.
    /// 597 mounted / 583 on /api** (2026-11-26, kanban t_d7474aee): `DELETE /api/admin/users/:id` — the
    /// admin delete-user door. One leaf, on `/api**`, so the 14 root-level mounts are unchanged.
    /// 595 mounted / 581 on /api** (2026-11-26, kanban t_7d182634, David's fleet-standard auth
    /// path): the SAME `auth::router` mounted a second time at `/api/v1/auth` — its 18 leaves are
    /// now counted at both prefixes (+18) — and the standalone `POST
    /// /api/v1/auth/close-account` route retired from `main.rs`, because that router's guarded
    /// group carries the same handler behind the same `auth_middleware` (-1) = +17. Every new path
    /// is on `/api**`, so the 14 root-level mounts are unchanged. `/api/auth/*` was NOT removed:
    /// it is a permanent alias, and 22 files (the served login pages and the admin console among
    /// them) still call it.
    /// 603 mounted / 589 on /api** (2026-11-27, kanban t_42872c18, the plan-request queue):
    /// `GET`+`PATCH /api/v1/admin/plan-requests[/:id]` (the cross-tenant operator queue) and
    /// `POST /api/v1/plan-requests` (the signed-in customer door) — three leaves, all on `/api**`,
    /// so the 14 root-level mounts are unchanged.
    /// 605 mounted / 591 on /api** (2026-11-30): `POST /api/billing/checkout/session` — the in-app
    /// card checkout minted in commit 0ba5c17 (kanban t_da0e10b9). That commit added the leaf and left
    /// this pin at 604, so `cargo test` was RED on a shipped, unrelated feature until this entry: the
    /// count below is the number the walk itself reports, and the 14 root-level mounts are unchanged.
    /// 608 mounted / 594 on /api** (2026-11-30, kanban t_766caf1a, the real duplicate merge).
    /// The walk reported 608 for the tree this card started on, so the pin below had already fallen
    /// one behind a leaf some earlier commit mounted without moving it; this card's two leaves took
    /// the count from 606 to 608:
    /// `POST /api/account-match/merge` (dry run + confirm) and `GET /api/account-match/merges` (the
    /// merge log) — two leaves on `/api**`, both private by default and both behind the module's own
    /// plan gate, so the 14 root-level mounts are unchanged.
    /// 614 mounted / 600 on `/api**` (2026-11-30, David, 2026-11-30, Flawless Follow-Up): six leaves,
    /// all on `/api**` and all behind the campaigns module gate — `GET/PUT
    /// /api/campaigns/{id}/followup`, `PUT /api/campaigns/{id}/followup/branches`, `DELETE
    /// /api/campaigns/{id}/followup/branches/{step}`, `POST /api/campaigns/{id}/followup/run-now`,
    /// `GET|POST /api/campaigns/{id}/engagement-triggers` (one path, two methods) and `DELETE
    /// /api/campaigns/engagement-triggers/{id}`. The 14 root-level mounts are unchanged.
    /// 633 mounted / 617 on `/api**` (2026-11-30, kanban t_adec685a, THE CLIENT PORTAL): +19 mounts.
    /// Twelve are the client's own API on the portal host — `/api/portal/link`, `/link/consume`, `/me`,
    /// `/deals`, `/messages` (GET+POST), `/messages/{id}`, `/messages/{id}/reply`, `/files` (GET),
    /// `/files/sign`, `/files/{id}/complete`, `/files/{id}/download`, `/files/{id}` (DELETE) — all
    /// allowlisted in [`PUBLIC_ROUTES`] because the credential is the `x-portal-token` header the
    /// boundary cannot read. Five are the team's session-authenticated surface
    /// `/api/portal-admin/{clients,settings,invite,revoke,files,files/{id}/download,files/{id}}`, on NO allowlist. The
    /// other two are the page itself (`/portal` and its slash twin), which are root-level served
    /// surfaces like `/s/:tenant_id/support` — so the root-level count moves from 14 to 16, not because
    /// the API grew but because the portal page is a document the app renders.
    /// 635 mounted / 619 on `/api**` (2026-11-30, kanban t_77b0289a, ONE BRANDING RECORD): +2, both on
    /// `/api**` and both the branding screen's own arm — `GET|PUT /api/account/branding` (one path, two
    /// methods, read and its ONE writer). The 16 root-level mounts are unchanged.
    /// 637 mounted / 620 on `/api**` (2026-11-30, kanban t_43877c1d, THE CLIENTS SCREEN): +2, both on
    /// `/api**` and both the team's own surface beside the invite door — `GET
    /// /api/portal-admin/clients` (the state of every client, derived from `portal_login_tokens`) and
    /// `POST /api/portal-admin/revoke`. Invite, resend and copy share the ONE `/api/portal-admin/invite`
    /// writer that was already mounted, so no third path was added for them. The 16 root-level mounts
    /// are unchanged.
    /// 642 mounted / 625 on `/api**` (2026-11-30, kanban t_4241f51d, THE PAYMENT PROCESSORS): +5, all on
    /// `/api**`. Two are the processor-choice surface (`GET|PUT /api/payment-processors`, one path with
    /// both methods, plus `POST /api/payment-processors/:provider/test`), three are the signed receivers
    /// (`POST /api/payment-webhooks/{stripe,nmi,epi}`, all on PUBLIC_ROUTES because a provider holds no
    /// session and the signature is the credential). The 17 root-level mounts are unchanged.
    /// 645 mounted / 628 on `/api**` (2026-11-30, kanban t_d1a19cf8, PER-PLAN PROCESSOR DISPATCH): +3, all
    /// on `/api**`, and the 17 root-level mounts are unchanged — `GET /api/billing/checkout/status` (what
    /// the buyer's return page may say; private), `GET /api/payment-webhooks/checkout-return` (NMI's
    /// Three-Step Redirect hop, PUBLIC because a browser carries no session, and it cannot seat a plan),
    /// and `POST /api/public/booking/orders/:id/deposit` (the booking deposit on the workspace's own
    /// processor; public by the same rule as the order it belongs to).
    /// 646 mounted / 629 on `/api**` (2026-11-30, kanban t_2e9c4d0e, PURCHASE → CRM): +1 on `/api**`,
    /// the 17 root-level mounts unchanged — `POST /api/v1/webhooks/purchase`, the door a selling app
    /// posts to on payment success. It rides the shared internal key (named in `INTERNAL_ROUTES`) and
    /// the handler verifies it again, fail-closed, exactly like its tag-sync sibling.
    /// 647 mounted / 630 on `/api**` (2026-11-30, kanban t_dcd01365, REMOVE TEST ROWS): +1 on
    /// `/api**`, the 17 root-level mounts unchanged — `POST /api/v1/admin/test-rows`, the operator's
    /// dry-run-first purge of rows that prove themselves test rows. It is mounted as a nest on its
    /// full path (like `/api/v1/admin/plan-requests`) and carries the platform-admin gate on the
    /// router itself, so it can never be reached by a customer session or an API key.
    /// 660 mounted / 639 on `/api**` / 21 root-level (2026-12-01, kanban t_c335f8fa, CARDDAV): +8
    /// since the 652 pin. SIX are this card's, in two credential shapes. Three are the DAV tree
    /// itself at the ROOT — `/dav` (the bare URL, 301 to its slash), `/dav/` (the discovery root) and
    /// `/dav/*path` (every principal, address book and card) — read from `src/dav/mod.rs` through a
    /// `NESTS` row with an empty prefix because `main.rs` MERGES that router; it sits OUTSIDE the
    /// `/api**` boundary on purpose (a DAV client cannot send a bearer token, so the dispatcher
    /// answers its own 401 Basic challenge). Two are the console half on `/api**` —
    /// `GET|POST /api/dav/app-passwords` and `DELETE /api/dav/app-passwords/:id` — on NO allowlist
    /// (session only: minting a credential that reads the whole address book must not be reachable
    /// with an issued key). The third root mount is `/.well-known/carddav`, a bare `.route(..)` in
    /// `main.rs` because RFC 6764 fixes that path. The SEVENTH is not this card's: it arrived in
    /// f95dcc5 ("an operator can create a customer workspace from the console") without moving this
    /// pin, so HEAD was already one over before this card opened — the walk's `left:` is the count,
    /// and the root-level tally moves 17 -> 21 (3 DAV + 1 well-known). The EIGHTH arrived after
    /// this card opened — one more `/api` mount from the money/positions work that landed in
    /// e059f23/e8fef5b — so the `api` pin moves 638 -> 639 and the total 659 -> 660.
    /// 668 mounted / 646 on `/api**` / 22 root-level (2026-12-01, kanban t_97689541, HOT LEAD → TASK):
    /// +5 on `/api**`, the 22 root-level mounts unchanged. FOUR are the workspace task list
    /// (`/api/tasks`, `/api/tasks/:id`, `/api/tasks/:id/complete`, `/api/tasks/:id/reopen` — the item
    /// and collection paths each carry several verbs, and the walk counts a path once per `.route`),
    /// reached through a new `NESTS` row; the FIFTH is the hot-lead bar
    /// `GET|PUT /api/scoring/lead-tasks` on the existing scoring router. All five are session-only:
    /// measured anonymous they answer 401, and none is named on an allowlist.
    /// 661 mounted / 639 on `/api**` / 22 root-level (2026-12-01, kanban t_06fe2335, CALDAV): +1,
    /// a ROOT-level mount — `/.well-known/caldav`, RFC 6764's entry for a calendar client, which
    /// Apple Calendar probes before anything else. The `/dav…` mounts are unchanged in number: the
    /// calendar tree (`/dav/calendars/**`) is served by the SAME `/dav/*path` dispatcher that was
    /// already counted, because a second mount for the same tree would be a second auth path and a
    /// second body limit. `api` is unchanged: no new `/api` route (the console already had
    /// `GET /api/events`, which now also answers `?calendar=1`).
    /// 668 mounted / 646 on `/api**` / 22 root-level (2026-12-02, kanban t_8bba7f5d): -2 on `/api**` —
    /// `GET /api/public/booking/orders/:id` and `PUT .../bookings/:booking_id/creative` were retired.
    /// Neither had a consumer anywhere in the fleet (no page, no email link, no script): the buyer's own
    /// screen is the signed manage link and the confirmation email asks for artwork by reply. A public
    /// read of any order by uuid that nothing links to is enumeration surface, not a feature.
    /// 670 mounted / 648 on `/api**` / 22 root-level (2026-12-01, kanban t_a43781bc, REVIEW REQUEST):
    /// +2 on `/api**` — `POST /api/campaigns/review-request` (build the ask + reminder and arm the
    /// deal-won trigger in one call) and `GET /api/campaigns/:id/preview` (the exact message the
    /// runner would send, rendered by the runner's own renderer). Both are session-only and neither
    /// is named on an allowlist; the 22 root-level mounts are unchanged.
    /// 695 mounted / 673 on `/api**` / 22 root-level (2026-12-02, kanban t_49566d49, CALENDAR MIRROR):
    /// +2 on `/api**` — `GET|POST /api/booking/calendars/:id/external-calendar` (the console's mirror
    /// state + "sync now") and `POST /api/external/bookings` (the keyed intake a spoke books through,
    /// named in `API_KEY_ROUTES`). The booking-page and admin doors are unchanged.
    /// 693 mounted / 671 on `/api**` / 22 root-level (2026-12-02, kanban t_95b5125d, GROWTH TOOLS):
    /// +25 on `/api**` — the growth module's 24 session routes PLUS its two ANONYMOUS surfaces
    /// (`GET|POST /api/public/growth/prequal/:slug` and `GET /api/public/growth/report/:token`).
    /// The walk counts a path once per `.route`, so the prequal pair is one path and the public
    /// total is two. The session routes are session-only (an issued key reaches the same handlers
    /// through `/api/agent/growth/…`); the two public paths are the only anonymous entries, both
    /// named in `PUBLIC_ROUTES`.
    /// 700 mounted / 678 on `/api**` / 22 root-level (2026-12-04, RE-MEASURED while the eight-slot
    /// campaign journey was built, kanban t_188484de): +1 on `/api**` — the booking attendance mark
    /// `POST /api/booking/orders/:id/attendance` (an operator records whether the demo was attended,
    /// which is what enters the journey's no-show arm). It shipped on the booking router without
    /// moving this pin, because the deploy gate does not run `cargo test`. The number pinned below is
    /// the one this walker reports (`left`), never `scripts/route-census.py`'s.
    /// 702 mounted / 680 on `/api**` / 22 root-level (2026-12-04, FEEDBACK TRIAGE): +2 on `/api**` —
    /// the feedback router itself (`/api/feedback` submit+read, `/api/feedback/:id` the operator's
    /// state change: open / reviewed / resolved) joined `NESTS`, so the census can see it at last.
    /// Both paths sit behind that router's own auth middleware and join no allowlist; the 22
    /// root-level mounts are unchanged.
    /// 703 mounted / 681 on `/api**` / 22 root-level (2026-12-05, RECURRING REVENUE): +1 on
    /// `/api**` — `GET /api/billing/revenue`, the operator's MRR/ARR read. It is platform-admin
    /// only inside the handler (the same gate as `/api/billing/readiness`), joins no allowlist, and
    /// the 22 root-level mounts are unchanged.
    /// 707 mounted / 685 on `/api**` / 22 root-level (2026-12-07, FIELD CATALOGUE): +2 on `/api**` —
    /// `GET /api/external/contact-fields` and `GET /api/external/tags`, the catalogue and tag names a
    /// capture app's field mapper reads (kanban t_8a337e7b). Both read-only, key-scoped, no new
    /// permission. NOTE, measured with `git stash` this same day: HEAD BEFORE this change walked
    /// 705/683 while the pin still said 704/682 — the census test was already one `/api**` route red
    /// at HEAD (a route mounted between the 2026-12-06 monitoring commit and now without a pin
    /// move). The numbers below are the TRUE walk: 705 + 2 = 707 and 683 + 2 = 685.
    /// 704 mounted / 682 on `/api**` / 22 root-level (2026-12-06, MONITORING PROFILES): +1 on
    /// `/api**` — the account-health profile list the Monitoring screen now reads instead of asking
    /// the operator to paste a profile id (kanban t_d075e1d8, commit a26bbb4). It shipped without
    /// moving this pin — the deploy gate does not run `cargo test`, which is how a stale census
    /// survives a green deploy. No allowlist entry: the handler scopes on the caller's own workspace.
    /// 708 mounted / 686 on `/api**` / 22 root-level (2026-12-07, BYOK PURCHASE DOOR): +1 on
    /// `/api**` — `GET /api/external/whoami` (kanban t_7006ae48), the workspace-identity read a spoke
    /// uses to translate its own key into a CoreSwift tenant id instead of calling the shared-key
    /// lookup. Read-only, key-scoped, on `API_KEY_ROUTES`. The purchase door moved from
    /// `INTERNAL_ROUTES` to the new `DUAL_CREDENTIAL_ROUTES` — no mount added or removed there, and
    /// the 22 root-level mounts are unchanged.

    /// 780 mounted / 758 on `/api**` / 22 root-level (2026-12-11, TWO RAILS AT THE TILL): +2 on
    /// `/api**` — `POST /api/payment-webhooks/paypal` (the PayPal rail's verified receiver) and
    /// `GET /api/payment-webhooks/paypal-return` (the browser hop that captures the approved order;
    /// it seats no plan). Both are public by the same rule the other receivers follow: a provider and
    /// a returning browser carry no session. Re-measured from the router, never incremented by hand.
    ///
    /// 778 mounted / 756 on `/api**` / 22 root-level (2026-12-11, THE POWERED-BY BADGE): +3 on
    /// `/api**` — `GET|PUT /api/calendar-host/badge` (an account's own badge switch and read — one
    /// `.route` with two verbs, so two mounts; ARCHITECTURE 4.18, commits a55af25 + f23e020) and
    /// `GET /api/public/booking/badge`, the badge a public booking page paints (f23e020). Both
    /// commits landed without moving this pin, so the census test was red at HEAD (kanban
    /// t_12f534d3 caught it while shipping rule 4.14). Re-measured from the router, never incremented
    /// by hand. The 22 root-level mounts are unchanged.
    ///
    /// 775 mounted / 753 on `/api**` / 22 root-level (2026-12-11, THE CUSTOMER'S OWN DOORS):
    /// +1 on `/api**` from `DELETE /api/v1/plan-requests/:id` (1a342d2, a customer withdraws their
    /// own plan request) and +1 from `GET /api/v1/public/widgets/:id/embed` (7cdb7d7, the widget a
    /// customer installs). Both commits landed without moving this pin, so the suite was red at
    /// HEAD for a day; re-measured from the router, never incremented by hand.
    ///
    /// 773 mounted / 751 on `/api**` / 22 root-level (2026-12-10, EMAIL FAILURE VISIBILITY):
    /// +1 on `/api**` from `POST /api/comms/messages/:id/retry` (kanban t_c4fe7851), the re-queue
    /// door for a failed email. One handler, one mount — the communications router is nested once.
    /// The 22 root-level mounts are unchanged.
    ///
    /// 772 mounted / 750 on `/api**` / 22 root-level (2026-12-09, SIGN OUT OF ALL DEVICES): +2 on
    /// `/api**` from `POST /auth/logout-all` (kanban t_6b91f406 landing work), which the auth
    /// router mounts under BOTH `/api` and `/api/v1` like every other route on its guarded group —
    /// one handler, two mounts, so the census moves by two. The 22 root-level mounts are unchanged.
    ///
    /// 770 mounted / 748 on `/api**` / 22 root-level (2026-12-09, THE `/api/v1` SURFACE IS VISIBLE
    /// AT LAST + the address at onboarding): +1 on `/api**` from `GET /api/calendar-host/check`
    /// (kanban t_5cff4029, the live "is this name free" preview) and +33 from the five `/api/v1`
    /// sub-mounts and the sequence-event inbox, which `mounted_routes()` had never been able to see
    /// (it parses `.route(` literals, and a `.nest(` inside `api_v1::router` is not one). Those
    /// routes were MOUNTED all along — `every_allowlist_entry_names_a_mounted_route` was simply red
    /// about them, which is exactly the "a mount this table cannot see is a surface nobody reviews"
    /// case the NESTS table exists for. Re-measured from the router, never incremented.
    ///
    /// +1 mount / +1 path (2026-12-12, kanban t_ea3474c1 — the list Welcome automation):
    /// `GET|PUT /api/lists/:id/welcome` (one `.route(..)` call, two methods) on the lists router,
    /// behind the same auth middleware as every sibling, so it joins no allowlist. Re-measured from
    /// the router: 781 mounted `.route(..)` calls / 759 on `/api**` (781 = 759 /api + the 22
    /// root-level mounts).
    ///
    /// +5 mounts / +5 paths (2026-12-13, kanban t_ab92eb5a — the operator agents' draft queue):
    /// `/api/agent-drafts` (GET queue + POST insert), `/generate`, `/summary`, `/:id/approve` and
    /// `/:id/decline`, all on `agent_drafts::router` and all on the key allowlist above. Re-measured
    /// from the router: 789 mounted `.route(..)` calls / 767 on `/api**` (789 = 767 /api + the 22
    /// +3 on 2026-12-13 for the mail assistant's new arms: `POST /api/ai/actions/preview`,
    /// `POST /api/ai/actions/apply` and `GET /api/mail/needs-reply`.
    ///
    /// +5 mounts / +4 on `/api**` (2026-12-22, kanban t_b6748c6a — the public newsletter subscribe
    /// door): `GET /api/public/newsletter/:token`, `POST /api/public/newsletter/:token/subscribe`
    /// and `POST /api/public/newsletter/:token/unsubscribe` on the `newsletter_public::public_router`
    /// nest, plus the hosted page `GET /s/subscribe/:token` at the root. `GET /api/lists/subscribers`
    /// (console read) lives on the lists router and was picked up by the existing lists nest row.
    /// Re-measured from the router: 813 mounted `.route(..)` calls / 789 on `/api**` (813 = 789
    /// /api + the 24 root-level mounts).
    ///
    /// +1 mount on `/api**` (2026-12-23, kanban t_030e1845 — the per-address Library signature
    /// chooser): `POST /api/private-email/signature/preview` returns what the Inbox -> Mailboxes ->
    /// Edit chooser would print for a choice not saved yet. It sits on the private-email router
    /// behind the same auth middleware as every sibling there, so it joins no allowlist. Re-measured
    /// from the router: 814 mounted `.route(..)` calls / 790 on `/api**` (814 = 790 /api + the 24
    /// root-level mounts).
    ///
    /// +2 mounts on `/api**` (2026-12-23, kanban t_5fe3ab07 — the shared fleet Telnyx account):
    /// `GET|POST /api/admin/telnyx-numbers` attaches an existing fleet number to a workspace and
    /// `DELETE /api/admin/telnyx-numbers/:id` detaches it. Both sit on the admin router behind
    /// `require_platform_admin_middleware`, so they join no allowlist. Re-measured from the router:
    /// 816 mounted `.route(..)` calls / 792 on `/api**` (816 = 792 /api + the 24 root-level mounts).
    ///
    /// +4 mounts on `/api**` (2026-12-25, kanban t_000d7e38 — the SwiftImpact agency roster):
    /// `GET|POST /api/agency/clients`, `PUT|DELETE /api/agency/clients/:id`,
    /// `POST /api/agency/clients/:id/access` and `GET /api/agency/client/analytics`. All sit on
    /// the tenant-scoped `/api/agency` router behind `auth_middleware` (the agency account's
    /// `tenants.is_agency` check is in-handler, the client analytics login is restricted at the
    /// middleware), so they join no allowlist. Re-measured from the router:
    /// 820 mounted `.route(..)` calls / 796 on `/api**` (820 = 796 /api + the 24 root-level mounts).
    ///
    /// +1 mount on `/api**` (2026-12-25, kanban t_f5b95f1b — the company writer the SwiftImpact
    /// agency → CoreSwift client sync pushes a client's business to): `POST /api/external/companies`
    /// on the external router, on `API_KEY_ROUTES` (a write arm: `read_only` keys are refused by the
    /// role check). It creates no contact — that half stays on `POST /api/external/contacts`.
    /// +2 mounts on `/api**` (2026-12-26, kanban t_bed661fe — the template library's newer doors):
    /// `POST /api/v1/templates/:id/clone` and `POST /api/v1/templates/catalogue/refresh`, both on
    /// `API_KEY_ROUTES` as write arms (a `read_only` key is refused them). The single-template read
    /// joined the EXISTING `GET /api/v1/templates/:id` route (no new mount) and is on
    /// `READ_ONLY_KEY_ROUTES`. Neither activates a campaign nor sends.
    /// +3 mounts on `/api**` (2026-12-26, kanban t_30de16b1 — the link-tagging engine):
    /// `GET /api/tracked-links/catalog`, `GET /api/tracked-links/:id/clicks` and
    /// `GET /api/tracked-links/contact/:contact_id/activity`, all on the authenticated tracked-links
    /// router (no allowlist entry needed). Re-measured from the router:
    /// 826 mounted `.route(..)` calls / 802 on `/api**` (826 = 802 /api + the 24 root-level mounts).
    /// +1 mount on `/api**` (2026-12-26, kanban t_e9ff3e4f — the Link types card): `PATCH /api/tracked-links/catalog/:slug`
    /// on the authenticated tracked-links router (no allowlist entry needed). Re-measured from the router:
    /// 827 mounted `.route(..)` calls / 803 on `/api**` (827 = 803 /api + the 24 root-level mounts).
    /// +1 mount on `/api**` (2026-12-27, kanban t_a332b4b2 — per-list newsletter opt-out):
    /// `POST /api/public/newsletter/:token/subscriptions` on the `newsletter_public::public_router`
    /// nest, on the public allowlist like its three sibling arms (same public token, same rate
    /// limiter). Re-measured from the router: 828 mounted `.route(..)` calls / 804 on `/api**`
    /// (828 = 804 /api + the 24 root-level mounts).
    /// +1 mount on `/api**` (2026-12-27, kanban t_975b9a01 — Giraudy CEO report: campaign steps
    /// could not be edited after creation): `PATCH|PUT /api/campaigns/:id/steps/:step_id` on the
    /// authenticated campaigns router (one `.route(..)` call, two methods; no allowlist entry
    /// needed). The unscoped `PATCH /api/campaigns/steps/:step_id` already existed and is
    /// unchanged. Re-measured from the router: 837 mounted `.route(..)` calls / 813 on `/api**`
    /// (837 = 813 /api + the 24 root-level mounts) — +8 for the IncentiveSwift campaign picker
    /// (kanban t_e85434ec: 6 on `/api/incentiveswift` + 2 on `/api/campaigns`).
    /// +6 mounts on `/api**` (2026-12-28, kanban t_60fb3c21 — the daily call list): the SAME three
    /// arms on two mounts, the console's `/api/call-list` router and the issued-key
    /// `/api/v1/call-list` nest (`GET today`, `POST results`, `GET contact/:id` each). The walk
    /// reported 849 BEFORE these six (the 837 pin below had already fallen 12 behind the tree), so
    /// the number pinned is the one the walk reports now: 855 mounted `.route(..)` calls / 831 on
    /// `/api**` (855 = 831 + the 24 root-level mounts).
    /// +16 mounts (2026-12-28, kanban t_7b2f3629 — "Mark job done" + referrals): the job-done and
    /// referral arms on two mounts each (`/api/job-done` + `/api/v1/job-done`: 2 arms each = 4;
    /// `/api/referrals` + `/api/v1/referrals`: 5 arms each = 10) plus the two anonymous root mounts
    /// for the personal referral link (`GET /r/:code`, `GET|POST /api/public/referral/:code`).
    /// Re-measured: 871 mounted `.route(..)` calls / 846 on `/api**` (871 = 846 + 25 root-level).
    /// +7 mounts (2026-12-28, kanban t_57952d51 — industry packs): the console mount (3 arms) + its
    /// anonymous `/catalog` (1) + the issued-key `/api/v1` nest (3). Re-measured: 878 mounted
    /// `.route(..)` calls / 853 on `/api**` (878 = 853 + 25 root-level).
    /// +6 mounts (2026-12-28, kanban t_b1f2de71 — AI next step on the contact record): the console
    /// mount (5 arms: box read, generate, approve, dismiss, edit) + the issued-key `/api/v1` nest
    /// (the same 5) would be 10, but the census counts `.route(..)` CALLS, not resolved paths: 5 in
    /// `next_step::routes` (shared by both mounts) + 1 for `PATCH /api/agent-drafts/:id` (the Edit
    /// arm on the existing approval queue) = +6. Re-measured from the router: 884 mounted
    /// `.route(..)` calls / 859 on `/api**` (884 = 859 + 25 root-level).
    /// +2 mounts (2026-12-28, kanban t_8b1f5c98 — money left on the table): `GET report` and
    /// `POST follow-up` in `money_left::routes` (shared by the console mount and the issued-key
    /// `/api/v1` nest), so the census counts `.route(..)` CALLS, not resolved paths. Re-measured
    /// from the router: 889 mounted `.route(..)` calls / 864 on `/api**` (889 = 864 + 25 root-level).
    /// The three between 884 and this card's 887 came from card 19 (booking ad upload + the internal
    /// list door) — the walk reports what the router mounts, and THIS number is the one pinned.
    /// +4 mounts (2026-12-29, kanban t_3381e438 — message cap): settings, held, report and per-contact
    /// usage in `message_cap::routes` (shared by the console mount and the issued-key `/api/v1` nest),
    /// so the census counts `.route(..)` CALLS, not resolved paths. Re-measured from the router:
    /// 893 mounted `.route(..)` calls / 868 on `/api**` (893 = 868 + 25 root-level).
    /// +2 mounts (2026-12-29, kanban t_1064fdee — card 19: the ad after the instructions): the
    /// sponsor's approval on their private page (`POST /api/public/booking/ad/:token/decision`) and
    /// the calendar's inbound reply door (`POST /api/public/booking/ad-reply/:key`), both in
    /// `booking::public_router`. Re-measured from the router: 895 mounted `.route(..)` calls / 870 on
    /// `/api**` (895 = 870 + 25 root-level).
    /// Re-measured on the combined tree after card 2 (message cap: 4 `.route(..)` calls in
    /// `message_cap::routes`) and card 19 (booking ad sorting) both landed: 901 mounted `.route(..)`
    /// calls / 876 on `/api**` (901 = 876 + 25 root-level). THIS is the number the walk reports.
    /// +12 mounts (2026-12-29, kanban t_6adfc57b — card 4 quotes): `quotes::routes` (5 `.route(..)`
    /// calls, read once under the `/api/v1/quotes` nest; the console `/api/quotes` row's `router`
    /// body only calls `routes()`), `quotes::public_router` (5 `.route(..)` calls under
    /// `/api/public/quotes`), the `POST /api/pipelines/:id/quoted-stage` arm (+1), and the root-level
    /// customer page `GET /q/:code` (+1, outside `/api`). Re-measured from the router: 913 mounted
    /// `.route(..)` calls / 887 on `/api**` (913 = 887 + 26 root-level).
    /// +13 mounts (2026-12-29, kanban t_f606caf8 — card 5 e-signatures): `esign::routes` (8
    /// `.route(..)` calls, read once under the `/api/v1/esign` nest; the console `/api/esign` row's
    /// `router` body only calls `routes()`), `esign::public_router` (4 `.route(..)` calls under
    /// `/api/public/esign`) and the root-level signing page `GET /sign/:code` (+1, outside `/api`).
    /// Re-measured from the router: 926 mounted `.route(..)` calls / 899 on `/api**`
    /// (926 = 899 + 27 root-level).
    /// +16 mounts (2026-12-29, kanban t_b921e0e6 — card 6 invoices and payments): `invoices::routes`
    /// (9 `.route(..)` calls, read once under the `/api/v1/invoices` nest; the console `/api/invoices`
    /// row's `router` body only calls `routes()`), `invoices::public_router` (2 under
    /// `/api/public/invoices`), `invoices::pay_links_public_router` (2 under `/api/public/pay-links`),
    /// the NMI return hop `GET /api/payment-webhooks/invoice-return` (+1) and the two root-level
    /// customer pages `GET /i/:code` and `GET /buy/:code` (+2, outside `/api`). Re-measured from the
    /// router: 942 mounted `.route(..)` calls / 913 on `/api**` (942 = 913 + 29 root-level).
    /// +6 mounts (2026-12-29, kanban t_8b82d1c2 — card 9 win-back builder and report):
    /// `win_back::routes` (6 `.route(..)` calls, read once under the `/api/v1/win-back` nest; the
    /// console `/api/win-back` row's `router` body only calls `routes()`). Re-measured from the
    /// router: 948 mounted `.route(..)` calls / 919 on `/api**` (948 = 919 + 29 root-level).
    /// +3 mounts (2026-12-29, kanban t_c90937c7 — card 6B discount codes): `invoices::routes` gains
    /// `/coupons` (GET+POST) and `/coupons/:id` (GET+PUT+DELETE) (+2, read once under the
    /// `/api/v1/invoices` nest) and `invoices::pay_links_public_router` gains `POST /:code/coupon`
    /// (+1 under `/api/public/pay-links`). The extractor was REPAIRED on this card: Card 22 (canvas,
    /// d869fd0) closed the mount chain with `.with_state(state.clone());`, so the old
    /// `.with_state(state)\n}` end marker no longer matched and the census panicked on every run
    /// (`main_own_routes` now reads up to the `;` that ends the chain). Re-measured from the router
    /// after the repair: 950 mounted `.route(..)` calls / 921 on `/api**` at HEAD (the 2 over the last
    /// measurement are Card 22's own arms), and 953 / 924 with this card's three
    /// (953 = 924 + 29 root-level).
    ///
    /// CARD 6C (kanban t_2cfbb71f) adds five: `POST /:code/upsell/:offer_id/accept` and
    /// `POST /:code/upsell/:offer_id/decline` on `invoices::public_router` (+2 under
    /// `/api/public/invoices`), and `/offers` (GET+POST), `/offers/:id` (GET+PUT+DELETE) and
    /// `/:id/offers/:offer_id/refund` (POST) inside `invoices::routes()` (+3, read once under the
    /// `/api/v1/invoices` nest) → 958 / 929 (958 = 929 + 29 root-level).
    ///
    /// CARD 6E (kanban t_7ed58583) adds nine: `/affiliates` (GET+POST), `/affiliates/settings`
    /// (GET+PUT), `/affiliates/payouts` (GET+POST), `/affiliates/commissions` (GET),
    /// `/affiliates/commissions/:id/approve` (POST) and `/affiliates/:id` (GET+PUT) inside
    /// `invoices::routes()` (+6, read once under the `/api/v1/invoices` nest),
    /// `invoices::affiliates_public_router` `GET /:token` (+1 under `/api/public/affiliates`) and
    /// the two root-level pages `GET /a/:code` (the tracked affiliate link) and
    /// `GET /affiliate/:token` (the affiliate's statement) (+2, outside `/api`) → 967 / 936
    /// (967 = 936 + 31 root-level).
    ///
    /// CARD 6F (kanban t_134285b1 — digital delivery) adds fifteen: `/deliverables` (GET),
    /// `/deliverables/files/:file_id` (DELETE), `/deliverables/:product_id` (PUT),
    /// `/deliverables/:product_id/files` (POST), `/deliverables/:product_id/links` (POST),
    /// `/deliveries` (GET), `/deliveries/:id` (GET), `/deliveries/:id/revoke` (POST),
    /// `/deliveries/:id/restore` (POST) and `/deliveries/:id/resend` (POST) inside
    /// `invoices::routes()` (+10, read once under the `/api/v1/invoices` nest),
    /// `invoices::deliveries_public_router` `/:code` (GET) and `/:code/resend` (POST) (+2 under
    /// `/api/public/deliveries`), `POST /api/public/pay-links/:code/resend-receipt` (+1 under
    /// `/api/public/pay-links`) and the two root-level pages `GET /d/:code` (the buyer's
    /// thank-you + download page) and `GET /d/:code/f/:file_id` (the expiring signed hop)
    /// (+2, outside `/api`) → 982 / 949 (982 = 949 + 33 root-level).
    ///
    /// CARD 13 (kanban t_f7f2e9da — product catalogue) adds twenty: the product router's seventeen
    /// leaves (+17 inside `/api/products`, mounted a second time at `/api/v1/products` for an
    /// issued key — the leaves are counted once per exposed path, so `/api/v1/products/**` is a
    /// second set of 17 under `/api`), the public item JSON `GET /api/public/products/:slug` (+1
    /// under `/api`) and the two root-level pages `GET /shop/:slug` (the public gallery) and
    /// `GET /p/:slug` (one item's public page) (+2, outside `/api`) → 1002 / 967 (1002 = 967 + 35
    /// root-level).
    ///
    /// CARD 15 (kanban t_80381fca — subscriptions and renewal reminders) adds twenty-four as this
    /// table reads it: `subscriptions::routes` (15 `.route(..)` calls, once under the issued-key
    /// `/api/v1/subscriptions` nest — the console `/api/subscriptions` mount carries no allowlist
    /// entry and is left out), `subscriptions::public_router` (8 under `/api/public/subscriptions`)
    /// and the root-level customer page `GET /s/:token` (+1, outside `/api`) → 1028 / 991
    /// (1028 = 991 + 37 root-level).
    ///
    /// CARD 16 (kanban t_a3ccbad0 — sponsorship records and rebooking) adds five as this table
    /// reads it: `sponsorships::routes` (5 `.route(..)` calls, once under the issued-key
    /// `/api/v1/sponsorships` nest — the console `/api/sponsorships` mount carries no allowlist
    /// entry and is left out; no anonymous arm exists) → 1033 / 996 (1033 = 996 + 37 root-level).
    ///
    /// CARD 17 (kanban t_60eb93ed — government bid tracker) adds three as this table reads it:
    /// `bids::routes` (3 `.route(..)` calls — `/`, `/settings`, `/:id` — once under the issued-key
    /// `/api/v1/bids` nest; the console `/api/bids` mount carries no allowlist entry and is left
    /// out; no anonymous arm exists, a bid record is never public) → 1036 / 999 (1036 = 999 + 37
    /// root-level).
    /// CENSUS REPAIR + NEW MOUNTS (2026-12-30, kanban t_30a87823 — the no dead code sweep). The walk
    /// could not see two classes of live mount and both are repaired in THIS file:
    ///   * thirteen `.nest("..")` calls in `main.rs` had no NESTS row (`/api/products`, `/api/bids`,
    ///     `/api/subscriptions`, `/api/sponsorships`, `/api/templates`, `/api/playbooks`,
    ///     `/api/cadence`, `/api/outbox`, `/api/signatures`, `/api/business-profile`,
    ///     `/api/app-cards`, `/api/v1/admin/training`, `/t`) — served, called by the console, and
    ///     counted nowhere. `every_nest_main_rs_makes_has_a_row_in_the_table` now refuses a mount
    ///     with no row.
    ///   * a console builder that DELEGATES (`router()` -> `routes().layer(..)`) holds no literal of
    ///     its own, so the console alias of a key-nest family (`/api/invoices`, `/api/esign`, …
    ///     63 paths) read as "no route at all". `nest_literals` follows the delegate.
    ///   * `/api/v1/tags` and `/api/v1/analytics` were each listed TWICE in NESTS: one mount counted
    ///     twice. One row of each is deleted and `no_nest_row_is_listed_twice` refuses a repeat.
    /// The first real census after the repair: 1146 mounted `.route(..)` calls / 1107 on `/api**`
    /// (1146 = 1107 + 39 root-level). THREE of those were then DELETED by the same card because no
    /// screen, no tool, no doc and no allowlist named them: `GET /api/billing/features` (the legacy
    /// five-boolean readout, superseded by `/api/billing/entitlements`), `POST
    /// /api/booking/bookings/:id/cancel` (the console cancels by ORDER, which cancels its bookings)
    /// and `POST /api/booking/bookings/:id/creative/review` (the retired advertiser-creative flow —
    /// the sponsor's own decision at `/api/public/booking/ad/:token/decision` replaced it) →
    /// 1143 mounted / 1104 on `/api**` (1143 = 1104 + 39 root-level).
    /// THE PLAYBOOK LIBRARY v5 (2026-12-30, kanban t_0a9c4d69 — Card 18) adds 34 as this table
    /// reads it: `playbook_library::routes` (17 `.route(..)` calls) once under the issued-key
    /// `/api/v1/playbook-library` nest AND once under the console `/api/playbook-library` nest →
    /// 1187 mounted / 1148 on `/api**` (1187 = 1148 + 39 root-level, unchanged). Re-measured from
    /// the router, never incremented by hand.
    /// CARD 21 (2026-12-31, kanban t_92ce4d0a — the CoreSwift calendar add-on): the vendored
    /// `coreswift-calendar-options` crate is mounted with ONE `nest_service("/api", ...)` that merges
    /// its owner router (27 routes, `/api/calendar-options/...`), its `/v1` API (7, `/api/v1/...`),
    /// its iCal feed (1, `/api/ical/:token`) and its MCP server (1, `/api/calendar-options/mcp`),
    /// plus the public widget (3, `/api/public/calendar-options/booking/:cal/...`) — 39 routes, all
    /// on `/api`. RE-MEASURED from the router, never incremented by hand: the census had ALREADY
    /// drifted 17 behind HEAD before this card (route counts are pinned by a `cargo test` the deploy
    /// gate does not run), so the pin is the number the assertion below reports: 1267 / 1228
    /// (1267 = 1228 + the 39 root-level mounts). The two subcontractor-history routes (David
    /// 2026-12-31) are mounted on BOTH surfaces — /api/v1 and the console's /api/dispatch — so
    /// two routes move the census by four.
    /// THE PRICE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31): one public door
    /// (`/api/public/booking/c/:slug/calculator`) and the per-calendar pricing surface on both the
    /// key door (`/api/v1/dispatch/pricing*`, 3) — re-measured from the router: 1278 mounted /
    /// 1239 on `/api`.
    /// CARD 19 REMAINDER (kanban t_506b5608, 2026-12-31): twelve more mounts — four admin on the
    /// booking engine (the waiting list read + remove and the crew-link read/create/turn-off, in
    /// four `.route` calls) and eight public (join a waiting list, the booking-link prefill
    /// reference, and the six crew-link arms: code, verify, me, job state, photo upload, photo
    /// read). All on `/api`, the root-level count stays 39. Re-measured from the router: 1290
    /// mounted / 1251 on `/api`.
    ///
    /// +2 mounts (2026-12-31, kanban t_919dfdf5 — MILESTONE PLAYBOOKS v1): the per-account sending
    /// switch `GET|PUT /api/playbook-library/sending` (session or issued key; the router is mounted
    /// on the console and on `/api/v1`, so one `.route` call adds two mounts).
    ///
    /// AUDIT GAPS 2.11, 2.12, 7.20 AND 12.8 (2026-12-31) add 36, all on `/api`: presence (2), ticket
    /// teamwork (10), milestones on both credential surfaces (9 + 9), the customer's four pages, and
    /// the two provisioning doors. MERGED both lanes; the count below is what the router reports now.
    ///
    /// +2 mounts (2026-01-02, kanban t_7832c786 — CONSENT CAPTURE): the account's own consent
    /// wording `GET|PUT /api/consent/wording` and the capture evidence `GET /api/consent/captures`,
    /// both on `/api`.
    ///
    /// MEASURED 2026-01-02 (kanban t_7832c786): the pin read 1356 while the router reported 1358 —
    /// the two `/api/consent/connection` mounts from kanban t_1cddfe59 had landed without moving it,
    /// so this census was already red at HEAD before the capture routes (+2) were added: 1360.
    ///
    /// +3 mounts (2026-01-02, kanban t_dc73741d — the booking page's Core-Swift account doors):
    /// `/api/public/booking/account/signin`, `/signup` and `/session`, all on `/api`: 1363.
    #[test]
    fn the_census_shape_is_what_the_docs_say() {
        let mounted = mounted_routes();
        let api = mounted.iter().filter(|p| p.starts_with("/api")).count();
        assert_eq!(
            mounted.len(),
            1363,
            "mounted route count moved — update the census in the module docs. The number to pin is the one THIS assertion reports as `left`: mounted_routes() walks the router itself; scripts/route-census.py is a partial PARSER and a LOWER BOUND, never pin its total."
        );
        assert_eq!(
            api, 1324,
            "the /api mount count moved — re-read the census in the module docs"
        );
        // ...and the 39 root-level mounts are the served surfaces plus the inbound receivers plus
        // the DAV tree (`/portal/logo`, the three `/dav…` mounts and the two
        // `/.well-known/{carddav,caldav}` entries), plus the one shared legal page per document
        // kind `/legal/:doc_key` (kanban t_f8e502b0), plus the quote page `/q/:code` and the
        // signing page `/sign/:code`, plus the signed tracked-link hop `/t/:token` and its
        // completion arm `/t/:token/complete` (kanban t_30a87823 — the NESTS row had been missing).
        assert_eq!(mounted.len() - api, 39);
    }

    /// FLEET STANDARD §6 (docs/account-closure-erasure-standard-2026-11-24.md) — the exit doors are
    /// a signed-in HUMAN's alone, and that is structural, not promised.
    ///
    /// A machine credential must never be able to end or wipe a customer's account even when its
    /// agent is asked to: the two routes take a session only, and no allowlist entry may swallow
    /// them by template. The Custom Objects MCP surface (the fleet's one agent-facing tool list on
    /// this app) must expose no closure/erasure tool — its nine tools are objects, fields and
    /// records only. If anyone ever adds `erase_account` there, this test goes red before a
    /// customer's agent can call it.
    #[test]
    fn closure_and_erasure_are_session_only_and_never_reachable_by_an_agent() {
        const EXIT_DOORS: [&str; 2] = ["/api/auth/close-account", "/api/auth/erase-data"];
        for path in EXIT_DOORS {
            assert!(
                !is_api_key_route(path),
                "{path} must not be an issued-API-key route"
            );
            assert!(
                !is_internal_route(path),
                "{path} must not be a shared-key internal route"
            );
            assert!(!is_public_route(path), "{path} must not be anonymous");
            assert!(is_guarded_path(path), "{path} must sit inside the boundary");
            // No allowlist ENTRY (as a template) may match the door either: a `/api/auth/:x`
            // style entry would swallow it without the literal path ever appearing in the list.
            for entry in API_KEY_ROUTES
                .iter()
                .chain(INTERNAL_ROUTES.iter())
                .chain(DUAL_CREDENTIAL_ROUTES.iter())
            {
                assert!(
                    !matches_template(entry, path),
                    "allowlist entry '{entry}' swallows the exit door {path}"
                );
            }
        }

        // The agent-facing tool list on this app names objects, fields and records — never the
        // account itself.
        const FORBIDDEN_FRAGMENTS: [&str; 6] = [
            "close",
            "erase",
            "purge",
            "delete_account",
            "close_account",
            "erase_data",
        ];
        const EXPECTED_TOOLS: [&str; 11] = [
            "list_objects",
            "create_object",
            "describe_object",
            "archive_object",
            "add_field",
            "archive_field",
            "insert_record",
            "set_unique_together",
            "query_records",
            "update_record",
            "delete_record",
        ];
        assert_eq!(
            crate::custom_objects::mcp::TOOL_NAMES,
            EXPECTED_TOOLS,
            "the Custom Objects tool list changed — it must stay objects/fields/records only"
        );
        for name in crate::custom_objects::mcp::TOOL_NAMES {
            let lower = name.to_ascii_lowercase();
            for bad in FORBIDDEN_FRAGMENTS {
                assert!(
                    !lower.contains(bad),
                    "Custom Objects exposes '{name}', which names a closure/erasure action ('{bad}')"
                );
            }
        }
    }
}
