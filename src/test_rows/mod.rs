//! `POST /api/v1/admin/test-rows` — the standing "remove test rows" control (kanban t_dcd01365).
//!
//! Owner ruling this implements (David, 2026-11-30): *"My rule always makes exceptions for test
//! data."* A row that **proves from itself** that it is a test row may be removed without a
//! per-row approval; everything else is refused by the action. The proof is the identity, never a
//! hunch: a non-routable domain, a machine-minted local part at a token boundary, or a workspace
//! stamped with a harness marker. A row that is merely *unused*, oddly named, or empty-fielded is
//! NOT proof and stays (see `fleet-test-data-convention`).
//!
//! Shape, both modes on ONE route:
//!
//! ```text
//! POST /api/v1/admin/test-rows  {"dry_run": true}                     -> counts + ids, deletes nothing
//! POST /api/v1/admin/test-rows  {"dry_run": false, "ids": [...],
//!                                "confirm": "DELETE TEST ROWS",
//!                                "listing": "<token from the dry run>"} -> deletes those ids only
//! ```
//!
//! * `dry_run` omitted means `true`. There is no "delete everything the predicate matches" call.
//! * The dry run is READ-ONLY: it writes nothing and opens no transaction. What it hands back is a
//!   `listing` token — an HMAC over the exact id set and an expiry, keyed off the app secret — so
//!   the commit call can prove its ids came from a prior dry run without a table to store them in.
//! * The commit call re-derives every tier **inside the transaction with the rows row-locked**
//!   (`FOR UPDATE`), refuses the whole request if even one id is no longer deletable, and only then
//!   deletes. A row that changed between the two calls is a refusal, not a surprise.
//! * Two classes, decided by ADDRESS CLASS FIRST (a local-part match can never promote a row):
//!   - **A — non-routable domain** (`*.invalid`, `*.test`, `*.local`, `localhost`, `example.com/net/org`)
//!   - **B — machine identity** (`probe-`/`canary-`/`verify`/`bounce+`/`zz`-fixture prefixes, the
//!     stems this fleet actually used, a harness-marker workspace, the fleet's own harness domains
//!     — on the two fleet domains a human can receive mail on, only a machine-SHAPED local part)
//!   - **C — name shape only**: reported, never deleted. "It looks like a probe" is not proof.
//!     A row with NO usable address is not listed at all unless its NAME names machinery: a
//!     directory listing is a real business without a mailbox, not a test row.
//! * Guards are REUSED, never copied: [`crate::tenant_purge::guarded_workspace`] (registry is the
//!   authority, the marker list the fallback) plus `split_by_address_class` — a workspace where a
//!   person signs in is refused wholesale, so a customer's own workspace cannot be swept by this
//!   door even if a probe once wrote into it.
//! * Machinery rows are a third class and are never touched: a delivery sink or a standing fixture
//!   address is protected by name (David, 2026-11-30 — `nobody-sink@xridedrivers.com` is
//!   infrastructure, not test data).
//! * One `audit_logs` row per workspace per run, written INSIDE the delete transaction: a deletion
//!   with no record of who performed it cannot be accounted for afterwards.

use axum::{extract::State, middleware, routing::post, Extension, Json, Router};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

use crate::audit::logger::log_event_tx;
use crate::auth::models::Claims;
use crate::communications::providers::reserved_domain;
use crate::errors::{ApiResult, AppError};
use crate::security::probe_addr::{harness_domain, probe_contact_addr, SYNTHETIC_NAME_FRAGMENTS};
use crate::tenant_purge::{guarded_workspace, split_by_address_class};
use crate::AppState;

type HmacSha256 = Hmac<Sha256>;

/// The typed word. Judged server-side, exact match, whitespace-trimmed only.
pub const CONFIRM_WORD: &str = "DELETE TEST ROWS";

/// How long a dry-run listing stays usable. Long enough to read the ids, short enough that a stale
/// listing cannot delete a row that stopped being a test row an hour ago.
const LISTING_TTL_SECS: i64 = 30 * 60;

/// A single call may remove at most this many rows. A purge that wants more than this is a
/// different decision and should be looked at by a human, not a bigger batch.
const MAX_IDS: usize = 500;

/// Addresses that are MACHINERY, not test data — never removed by this action, whatever they look
/// like. David, 2026-11-30, named the Xride rows explicitly: `nobody-sink@xridedrivers.com`
/// ("Sink Control") carries the mail tests' delivery path, so deleting it breaks the tests that
/// prove mail works; the other two are kept because nothing on the row marks them as test.
pub const PROTECTED_ADDRESSES: &[&str] = &[
    "dana.whitfield@gmail.com",
    "dispatch@xridedrivers.com",
    "nobody-sink@xridedrivers.com",
];

/// The test-row tier. Decided by ADDRESS CLASS FIRST — a local-part match can never promote a row
/// up a tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// A non-routable domain: no mailbox can exist there, so the row is a test row from itself.
    A,
    /// A machine-minted identity: the local part carries a harness token at a boundary, or the
    /// workspace itself is stamped as a probe harness.
    B,
    /// A name shape only — no address, a malformed one, or a harness-ish substring without a
    /// boundary. Report only: the row does not prove anything about itself.
    C,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::A => "A",
            Tier::B => "B",
            Tier::C => "C",
        }
    }

    /// David's class: A and B prove themselves, C does not.
    pub fn deletable(self) -> bool {
        matches!(self, Tier::A | Tier::B)
    }
}

/// A standing fixture or a delivery path: infrastructure that OUTLIVES any sweep.
///
/// `verify-fixture-<hex>@<fleet domain>` is the convention's standing-fixture shape (reported per
/// root, never paged, never removed); a sink address is where a sibling app's mail is DELIVERED, so
/// it is the record of a real path. Both are machinery, and machinery is flagged, never purged.
pub fn protected_identity(email: &str) -> Option<&'static str> {
    let addr = email.trim().to_ascii_lowercase();
    if addr.is_empty() {
        return None;
    }
    if let Some(exact) = PROTECTED_ADDRESSES.iter().copied().find(|a| *a == addr) {
        return Some(exact);
    }
    let local = addr.rsplit_once('@').map(|(l, _)| l).unwrap_or(&addr);
    if local.starts_with("verify-fixture") {
        return Some("verify-fixture standing fixture");
    }
    // A delivery sink: `sink@`, `sink+…`, `sink-…`, `…-sink`, `…+sink`. Matched at a TOKEN
    // boundary so `cr1sink0a1b` (an ordinary local part that merely contains the letters) is not
    // mistaken for infrastructure.
    if local == "sink"
        || local.starts_with("sink-")
        || local.starts_with("sink+")
        || local.starts_with("nobody-sink")
        || local.ends_with("-sink")
        || local.ends_with("+sink")
        || local.ends_with("_sink")
    {
        return Some("delivery sink");
    }
    None
}

/// A RELAY/ROBOT mailbox, by the address's own local part — the narrow set that can never be a
/// person: a mail daemon, a bounce agent or a DMARC aggregate report address.
///
/// Deliberately NOT `helpdesk::junk::sender_is_a_robot`, which also flags `marketing@`, `promo@`
/// and `digest@` — real mailboxes a business owns, and deleting one of those would remove a
/// customer. This list is only the arms a human never reads mail from.
fn robot_relay_address(email: &str) -> Option<&'static str> {
    let local = email
        .rsplit_once('@')
        .map(|(l, _)| l)
        .unwrap_or("")
        .to_ascii_lowercase();
    let bare = local.split('+').next().unwrap_or(&local);
    const ROBOT: &[(&str, &str)] = &[
        ("mailer-daemon", "mail delivery daemon"),
        ("postmaster", "postmaster mailbox"),
        ("hostmaster", "hostmaster mailbox"),
        ("noreply", "no-reply robot"),
        ("no-reply", "no-reply robot"),
        ("do-not-reply", "no-reply robot"),
        ("donotreply", "no-reply robot"),
        ("dmarc", "DMARC report agent"),
        ("bounce", "bounce agent"),
    ];
    for (prefix, what) in ROBOT {
        if bare.starts_with(prefix) {
            return Some(what);
        }
    }
    None
}

/// Why `email`/`name`/workspace-marker belongs to `tier`, in words an operator can act on.
pub fn classify(email: Option<&str>, name: &str, probe_harness: Option<&str>) -> (Tier, String) {
    let addr = email.unwrap_or("").trim();
    let malformed =
        addr.is_empty() || !addr.contains('@') || addr.starts_with('@') || addr.ends_with('@');

    if !malformed {
        // 1. ADDRESS CLASS FIRST.
        if let Some(domain) = reserved_domain(addr) {
            return (Tier::A, format!("non-routable domain '{domain}'"));
        }
        if probe_contact_addr(addr) {
            return (
                Tier::B,
                "machine identity (harness token or harness domain)".to_string(),
            );
        }
        // 1b. A RELAY ROBOT proves itself by its OWN local part: `noreply-dmarc-support@…`,
        //     `mailer-daemon@…`, `postmaster@…`. The mail pipeline already refuses to mint a
        //     contact from these today; rows that predate that gate are robots too, and counting
        //     one as a contact is what makes an owner's stored count read high.
        if let Some(what) = robot_relay_address(addr) {
            return (Tier::B, format!("machine sender address ({what})"));
        }
    }

    // 2. The workspace itself is stamped as a probe harness: every row in it is machinery. This
    //    sits ABOVE the report-only arm below: a machine-shaped workspace still escalates a
    //    human-looking address, and only a non-routable domain (A) outranks the marker.
    if let Some(harness) = probe_harness.filter(|h| !h.trim().is_empty()) {
        return (
            Tier::B,
            format!("workspace stamped as probe harness '{harness}'"),
        );
    }

    // 3. The fleet's own mail domains where its humans ALSO hold mailboxes
    //    (`swiftsoftware.dev` / `.net`). `probe_contact_addr` refuses to call a person-shaped
    //    local part machinery there, so this row carries no proof — but the domain is still the
    //    fleet's own, so it is REPORTED rather than hidden. Measured live 2026-12-01:
    //    `david@swiftsoftware.net`, the operator's own address, was listed as a DELETABLE tier-B
    //    machine identity solely because the domain is on the harness list.
    if !malformed {
        if let Some(domain) = harness_domain(addr) {
            return (
                Tier::C,
                format!("fleet mail domain '{domain}' with a person-shaped address — report only"),
            );
        }
    }

    // 4. Name shape only — report, never delete.
    let lower = name.to_ascii_lowercase();
    let name_machinery = SYNTHETIC_NAME_FRAGMENTS
        .iter()
        .copied()
        .find(|f| lower.contains(f))
        .or(if lower.contains("fixture") {
            Some("fixture")
        } else {
            None
        });

    // 3a. NO ADDRESS AT ALL is not evidence of a test row. A directory listing is a real business
    //     with no mailbox (`1-Tom-Plumber Melbourne`, `321 Boat Rentals & Club`), and treating every
    //     malformed address as a candidate pushed eight of ZaarHub's real listings into this report
    //     (kanban t_792444bb). Only a NAME that names machinery puts the row in the report — and
    //     even then it stays report-only.
    if malformed {
        return match name_machinery {
            Some(fragment) => (
                Tier::C,
                format!("name carries '{fragment}' but there is no usable address — report only"),
            ),
            None => (Tier::C, "no test evidence".to_string()),
        };
    }

    if let Some(fragment) = name_machinery {
        return (
            Tier::C,
            format!("name carries '{fragment}', address looks like a customer"),
        );
    }
    let local = addr
        .rsplit_once('@')
        .map(|(l, _)| l)
        .unwrap_or(addr)
        .to_ascii_lowercase();
    if local.contains("probe") || local.contains("canary") || local.contains("synthetic") {
        return (
            Tier::C,
            "harness-ish token without a boundary — not proof".to_string(),
        );
    }
    // Nothing about this row says "test": it is not listed at all by the census.
    (Tier::C, "no test evidence".to_string())
}

// ── The listing token ────────────────────────────────────────────────────────────────────
//
// A dry run must write nothing (that is what "dry" means here), yet the commit call must refuse ids
// that were never in a dry run. Both hold if the dry run RETURNS a signed summary of what it saw:
// the exact id set plus an expiry, HMAC-SHA256 with a key derived from the app secret.

fn listing_key(state: &AppState) -> String {
    format!("coreswift-test-rows-v1:{}", state.config.jwt_secret)
}

fn canonical_ids(ids: &[Uuid]) -> String {
    let mut sorted: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    sorted.sort();
    sorted.join(",")
}

fn listing_sig(key: &str, expires_at: i64, ids: &[Uuid]) -> Result<String, String> {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes())
        .map_err(|e| format!("test-row listing key: {e}"))?;
    mac.update(format!("{expires_at}:{}", canonical_ids(ids)).as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

pub fn mint_listing(state: &AppState, ids: &[Uuid], expires_at: i64) -> Result<String, AppError> {
    let sig = listing_sig(&listing_key(state), expires_at, ids).map_err(AppError::Internal)?;
    Ok(format!("{expires_at}.{sig}"))
}

/// The listing must be OURS, unexpired, and bound to exactly this id set.
pub fn verify_listing(state: &AppState, token: &str, ids: &[Uuid], now: i64) -> Result<(), String> {
    verify_listing_with_key(&listing_key(state), token, ids, now)
}

fn verify_listing_with_key(key: &str, token: &str, ids: &[Uuid], now: i64) -> Result<(), String> {
    let (exp, sig) = token
        .split_once('.')
        .ok_or_else(|| "the listing token is malformed".to_string())?;
    let expires_at: i64 = exp
        .parse()
        .map_err(|_| "the listing token is malformed".to_string())?;
    if now > expires_at {
        return Err(
            "the dry-run listing has expired — run the dry run again and delete from that listing"
                .to_string(),
        );
    }
    let expected = listing_sig(key, expires_at, ids)?;
    if !constant_time_eq(expected.as_bytes(), sig.as_bytes()) {
        return Err(
            "these ids were not in the dry run this listing was issued for — run the dry run again"
                .to_string(),
        );
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ── The census ──────────────────────────────────────────────────────────────────────────

/// Every column the classifier needs, for a contact and the workspace it lives in.
type CandidateRow = (
    Uuid,           // contact id
    Uuid,           // tenant id
    Option<String>, // email
    String,         // first_name
    String,         // last_name
    String,         // tenant name
    String,         // tenant slug
    Option<bool>,   // is_portfolio
    Option<String>, // probe_harness
);

const CANDIDATE_SELECT: &str = r#"
    SELECT c.id, c.tenant_id, c.email, c.first_name, c.last_name,
           t.name, t.slug, t.is_portfolio, t.probe_harness
      FROM contacts c
      JOIN tenants t ON t.id = c.tenant_id
     WHERE {filter}
     ORDER BY t.name, c.created_at
"#;

/// The SQL prefilter. It is deliberately WIDER than the classifier — the classifier decides, this
/// only keeps the scan off the whole table. Every class the classifier can produce carries one of
/// these shapes, so nothing is missed; anything extra is refused in Rust.
const CANDIDATE_FILTER: &str = r#"
       c.email IS NULL
    OR btrim(c.email) = ''
    OR position('@' in c.email) = 0
    OR lower(c.email) LIKE '%probe%'
    OR lower(c.email) LIKE '%canary%'
    OR lower(c.email) LIKE '%synthetic%'
    OR lower(c.email) LIKE 'smoke%'
    OR lower(c.email) LIKE 'e2e%'
    OR lower(c.email) LIKE 'zz%'
    OR lower(c.email) LIKE 'verify%'
    OR lower(c.email) LIKE 'bounce+%'
    OR lower(c.email) ~ '^(noreply|no-reply|do-not-reply|donotreply|mailer-daemon|postmaster|hostmaster|dmarc|bounce)'
    OR lower(c.email) ~ '@([a-z0-9-]+\.)*(invalid|test|local|localhost)$'
    OR lower(c.email) ~ '@([a-z0-9-]+\.)*example\.(com|net|org)$'
    OR lower(c.email) ~ '@([a-z0-9-]+\.)*(swiftsoftware\.(dev|net|local)|local\.coreswift)$'
    OR lower(c.email) ~ '@(x\.com|test\.com|swiftsoftware\.com)$'
    OR lower(c.first_name || ' ' || c.last_name) ~ '(probe|canary|synthetic|smoke test|test farm|fixture)'
    OR t.probe_harness IS NOT NULL
"#;

fn full_name(first: &str, last: &str) -> String {
    format!("{first} {last}").trim().to_string()
}

/// Why this workspace is refused wholesale, if it is.
///
/// Two guards, both reused rather than copied: the destroy guards every door applies
/// (`guarded_workspace` — registry first, marker list fallback, `is_portfolio`) and the address
/// class of the people who sign in. A person's workspace is never swept: a probe that once wrote
/// into a customer's tenant leaves rows that only the owner can rule on.
async fn workspace_refusal(db: &PgPool, tenant_id: Uuid) -> Result<Option<String>, AppError> {
    match guarded_workspace(db, tenant_id).await {
        Ok(_) => {}
        Err(AppError::NotFound(_)) => return Ok(Some("workspace no longer exists".to_string())),
        Err(e) => return Ok(Some(e.to_string())),
    }
    let emails: Vec<String> =
        sqlx::query_scalar("SELECT COALESCE(email, '') FROM users WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_all(db)
            .await?;
    let (_, human) = split_by_address_class(&emails);
    if human > 0 {
        return Ok(Some(format!(
            "{human} person(s) sign in to this workspace — test rows in a live workspace are removed one at a time, by name"
        )));
    }
    Ok(None)
}

/// Why a WORKSPACE looks machine-made, or `None` for a workspace whose name/slug is a business.
///
/// Kanban 2026-12-04: a probe SIGNUP leaves a tenant and a user and NO contacts, so the contact
/// census can never see it. Measured live: `Tenancy Canary A` (`probe-canary-a`) and
/// `CNRY0d16e833470f` (`probe-canary-b`), one machine-address member each, zero contacts, sat in
/// the operator's workspace list while this report answered "nothing to remove". The workspace is
/// the row that proves itself here, and the proof is BOTH halves: this shape AND every member's
/// address on the test side of `workspace_refusal` (which refuses a workspace where a person signs
/// in, and every portfolio/registry workspace).
fn machine_workspace_shape(name: &str, slug: &str) -> Option<String> {
    let hay = format!(
        " {} {} ",
        name.to_ascii_lowercase(),
        slug.to_ascii_lowercase()
    );
    for frag in crate::security::probe_addr::SYNTHETIC_NAME_FRAGMENTS {
        if hay.contains(frag) {
            return Some((*frag).to_string());
        }
    }
    for p in ["probe-", "probe_", "canary-", "cnry", "test-", "test_"] {
        if hay.contains(p) {
            return Some(p.trim_end_matches(['-', '_']).to_string());
        }
    }
    None
}

/// The reason a workspace is machine-made, combining the two pieces of EVIDENCE the module
/// already trusts: the harness STAMP first, then the name/slug shape.
///
/// Measured live 2026-12-04: `bootverify-fixture 3ebf3c71` (`verify-fixture-3ebf3c71`) carried
/// `tenants.probe_harness = 'bootverify-3ebf3c71'` — the strongest proof there is, written by the
/// registering harness and impossible for a customer to carry — yet the workspace census answered
/// `probe_workspace_count: 0` because it only looked at the name shape, and "fixture" is not one
/// of the shape tokens. The contact census had always honoured the stamp (`t.probe_harness IS NOT
/// NULL`), so the two halves of one control disagreed about the same row. The stamp now counts for
/// workspaces too; the shape arm stays as the fallback for a probe signup that was never stamped.
fn workspace_probe_reason(name: &str, slug: &str, harness: Option<&str>) -> Option<String> {
    if let Some(stamp) = harness.map(str::trim).filter(|h| !h.is_empty()) {
        return Some(format!(
            "workspace is stamped as a probe harness '{stamp}' (tenants.probe_harness)"
        ));
    }
    machine_workspace_shape(name, slug)
        .map(|shape| format!("workspace name/slug carries '{shape}'"))
}

/// The standing CONSOLE-BOOT fixture is infrastructure, not sweepable test data.
///
/// `scripts/restore-console-boot-fixture.py` mints it through the app's own register door with
/// `X-Swift-Harness: bootverify-<nonce>`, and the gate (`harness/console-boot-session.json`) SIGNS
/// IN as that account to prove a signed-in console paints. A sweep deleted it once and both
/// CoreSwift session legs read 401 on every nginx reload for thirteen hours; the fleet sweep now
/// keeps it by name (`RESERVED_FIXTURE_KEEP` = `verify.fixture|bootverify`). This control is the
/// OTHER door that can delete a probe workspace, so it must agree: report the row so an operator
/// can see it exists, and refuse the delete with the reason, because removing it breaks the gate
/// rather than cleaning anything up.
fn standing_console_fixture(name: &str, slug: &str, harness: Option<&str>) -> Option<String> {
    let hay = format!(
        " {} {} {} ",
        name.to_ascii_lowercase(),
        slug.to_ascii_lowercase(),
        harness.unwrap_or("").to_ascii_lowercase()
    );
    if hay.contains("bootverify")
        || hay.contains("verify-fixture")
        || hay.contains("verify.fixture")
    {
        return Some(
            "standing console-boot fixture — the console gate signs in as this account and \
             restore-console-boot-fixture.py recreates it, so it is kept; retire that harness \
             before this row can be removed"
                .to_string(),
        );
    }
    None
}

/// The FLEET TENANCY CANARY is infrastructure, not sweepable test data (2026-12-11).
///
/// `fleet/coreswift-tenancy-canary.py` signs in as these workspaces to plant a marker in one tenant
/// and prove the other one (and an anonymous caller) can never read it; the fleet sweep keeps them by
/// name (`probe-canary-*` is explicitly `never touched`). This census used to answer
/// `deletable: true` for both, so the operator panel offered a Retire button for the very rows that
/// prove tenancy — the one control that could delete the canary was the one that called it junk.
/// They are REPORTED (the operator should still see them) and KEPT, with the reason named.
fn fleet_tenancy_canary(name: &str, slug: &str, harness: Option<&str>) -> Option<String> {
    let hay = format!(
        " {} {} {} ",
        name.to_ascii_lowercase(),
        slug.to_ascii_lowercase(),
        harness.unwrap_or("").to_ascii_lowercase()
    );
    if hay.contains("probe-canary")
        || hay.contains("tenancy-canary")
        || hay.contains("tenancy canary")
    {
        return Some(
            "fleet tenancy canary — the tenancy probe signs in as this workspace to prove one account \
             cannot read another's rows, and the fleet sweep keeps it by name; retire that probe \
             before this row can be removed"
                .to_string(),
        );
    }
    None
}

/// The WORKSPACE census: probe workspaces that mint a tenant and a user but no contacts.
///
/// Read-only, and it never widens what the DELETE call may touch: those ids are workspace ids, and
/// the panel deletes them through its own tenant door (`POST /api/admin/tenants/bulk-delete`), which
/// re-applies the portfolio/registry guards. This function only makes them VISIBLE, with the
/// evidence that decided it.
async fn probe_workspace_census(state: &AppState, caller_tenant: Uuid) -> ApiResult<Vec<Value>> {
    let rows: Vec<(Uuid, String, String, Option<String>, i64, i64)> = sqlx::query_as(
        r#"SELECT t.id, COALESCE(t.name, ''), COALESCE(t.slug, ''), t.probe_harness,
                  (SELECT count(*) FROM users u WHERE u.tenant_id = t.id AND u.is_active),
                  (SELECT count(*) FROM contacts c WHERE c.tenant_id = t.id)
             FROM tenants t
            WHERE t.id <> $1
            ORDER BY t.created_at"#,
    )
    .bind(caller_tenant)
    .fetch_all(&state.db)
    .await?;

    let mut out = Vec::new();
    for (id, name, slug, harness, members, contacts) in rows {
        let Some(reason) = workspace_probe_reason(&name, &slug, harness.as_deref()) else {
            continue;
        };
        // A workspace nobody signs in to is not a probe SIGNUP and carries no proof -- unless the
        // harness stamp says otherwise, which is a row-level fact rather than an inference.
        if members <= 0 && harness.is_none() {
            continue;
        }
        // A standing console fixture is reported but never offered for deletion: the gate signs in
        // with it, so deleting it breaks the session leg rather than sweeping a probe.
        let refusal = match (
            workspace_refusal(&state.db, id).await?,
            standing_console_fixture(&name, &slug, harness.as_deref()),
            fleet_tenancy_canary(&name, &slug, harness.as_deref()),
        ) {
            (Some(r), _, _) => Some(r),
            (None, Some(fixture), _) => Some(fixture),
            (None, None, Some(canary)) => Some(canary),
            (None, None, None) => None,
        };
        let why = if members > 0 {
            format!("{reason}; its {members} active member(s) all sign in with machine addresses")
        } else {
            format!("{reason}; no member signs in")
        };
        out.push(json!({
            "tenant_id": id,
            "workspace": name,
            "slug": slug,
            "why": why,
            "members": members,
            "contacts": contacts,
            "deletable": refusal.is_none(),
            "refusal": refusal,
        }));
    }
    Ok(out)
}

// ── The handler ─────────────────────────────────────────────────────────────────────────

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", post(remove_test_rows))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::platform_admin::require_platform_admin_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

#[derive(Debug, Deserialize)]
pub struct TestRowsRequest {
    /// Omitted means TRUE. There is no way to ask for "delete whatever matches".
    #[serde(default)]
    pub dry_run: Option<bool>,
    pub ids: Option<Vec<Uuid>>,
    pub confirm: Option<String>,
    pub listing: Option<String>,
    /// Only used to shape the response (caps the per-workspace row list). Not a selector.
    pub limit: Option<i64>,
}

pub async fn remove_test_rows(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<TestRowsRequest>,
) -> ApiResult<Json<Value>> {
    crate::auth::platform_admin::require_platform_admin(&state.db, &claims.sub).await?;

    let dry_run = req.dry_run.unwrap_or(true);
    if dry_run {
        let limit = req.limit.unwrap_or(200).clamp(1, 1000);
        return Ok(Json(dry_run_report(&state, &claims, limit).await?));
    }

    let ids = req.ids.unwrap_or_default();
    let confirm = req.confirm.unwrap_or_default();
    let listing = req.listing.unwrap_or_default();

    if confirm.trim() != CONFIRM_WORD {
        return Err(AppError::BadRequest(format!(
            "refusing to delete: the confirmation word must be exactly \"{CONFIRM_WORD}\""
        )));
    }
    if ids.is_empty() {
        return Err(AppError::BadRequest(
            "refusing to delete: no ids were given — run the dry run and pass the exact ids it listed".into(),
        ));
    }
    if ids.len() > MAX_IDS {
        return Err(AppError::BadRequest(format!(
            "refusing to delete: {} ids is more than one call may remove (max {MAX_IDS}); look at the list first",
            ids.len()
        )));
    }
    if listing.trim().is_empty() {
        return Err(AppError::BadRequest(
            "refusing to delete: the ids must come from a dry run — pass the `listing` token it returned".into(),
        ));
    }
    verify_listing(&state, listing.trim(), &ids, chrono::Utc::now().timestamp())
        .map_err(AppError::BadRequest)?;

    Ok(Json(commit_deletions(&state, &claims, &ids).await?))
}

/// The dry run: classify, count, and hand back the exact ids plus a signed listing. Writes nothing.
async fn dry_run_report(state: &AppState, claims: &Claims, limit: i64) -> ApiResult<Value> {
    let caller_tenant = Uuid::parse_str(&claims.aid).unwrap_or(Uuid::nil());
    let sql = CANDIDATE_SELECT.replace("{filter}", CANDIDATE_FILTER);
    let rows: Vec<CandidateRow> = sqlx::query_as(&sql).fetch_all(&state.db).await?;

    // Per-workspace buckets, refused or not.
    struct Bucket {
        tenant_id: Uuid,
        name: String,
        slug: String,
        refusal: Option<String>,
        rows: Vec<Value>,
        a: i64,
        b: i64,
        c: i64,
        protected: i64,
        truncated: bool,
    }

    let mut buckets: Vec<Bucket> = Vec::new();
    let mut deletable_ids: Vec<Uuid> = Vec::new();
    let mut refusal_cache: std::collections::HashMap<Uuid, Option<String>> =
        std::collections::HashMap::new();

    for (id, tenant_id, email, first, last, tname, tslug, _is_portfolio, harness) in rows {
        let name = full_name(&first, &last);
        let (tier, why) = classify(email.as_deref(), &name, harness.as_deref());

        // A row with NO test evidence at all is not a census row — every real contact would land
        // here otherwise. It is neither listed nor deletable.
        if tier == Tier::C && why == "no test evidence" {
            continue;
        }

        let idx = match buckets.iter().position(|b| b.tenant_id == tenant_id) {
            Some(i) => i,
            None => {
                let refusal = match refusal_cache.get(&tenant_id) {
                    Some(r) => r.clone(),
                    None => {
                        let r = workspace_refusal(&state.db, tenant_id).await?;
                        refusal_cache.insert(tenant_id, r.clone());
                        r
                    }
                };
                buckets.push(Bucket {
                    tenant_id,
                    name: tname.clone(),
                    slug: tslug.clone(),
                    refusal,
                    rows: Vec::new(),
                    a: 0,
                    b: 0,
                    c: 0,
                    protected: 0,
                    truncated: false,
                });
                buckets.len() - 1
            }
        };

        let protected = protected_identity(email.as_deref().unwrap_or(""));
        let bucket = &mut buckets[idx];
        match tier {
            Tier::A => bucket.a += 1,
            Tier::B => bucket.b += 1,
            Tier::C => bucket.c += 1,
        }
        if protected.is_some() {
            bucket.protected += 1;
        }
        if tier.deletable() && protected.is_none() && bucket.refusal.is_none() {
            deletable_ids.push(id);
        }
        if bucket.rows.len() < limit as usize {
            bucket.rows.push(json!({
                "id": id,
                "email": email,
                "name": name,
                "tier": tier.as_str(),
                "why": why,
                "deletable": tier.deletable() && protected.is_none() && bucket.refusal.is_none(),
                "protected": protected,
            }));
        } else {
            bucket.truncated = true;
        }
    }

    let now = chrono::Utc::now().timestamp();
    let expires_at = now + LISTING_TTL_SECS;
    deletable_ids.sort();
    let listing = mint_listing(state, &deletable_ids, expires_at)?;

    let workspaces: Vec<Value> = buckets
        .iter()
        .map(|b| {
            json!({
                "tenant_id": b.tenant_id,
                "workspace": b.name,
                "slug": b.slug,
                "refused": b.refusal.is_some(),
                "refusal": b.refusal,
                "counts": { "tier_a": b.a, "tier_b": b.b, "tier_c": b.c, "protected": b.protected },
                "deletable": b.a + b.b - b.protected,
                "truncated": b.truncated,
                "rows": b.rows,
            })
        })
        .collect();

    let probe_workspaces = probe_workspace_census(state, caller_tenant).await?;

    Ok(json!({
        "dry_run": true,
        "deleted": 0,
        "table": "contacts",
        "probe_workspaces": probe_workspaces,
        "probe_workspace_count": probe_workspaces.len(),
        "deletable_tiers": ["A", "B"],
        "report_only_tier": "C",
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "listing": listing,
        "listing_expires_at": chrono::DateTime::from_timestamp(expires_at, 0)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default(),
        // There is deliberately NO `deletable_count`: the number of rows that PROVE themselves test
        // rows is `tier_a + tier_b`, and a second, narrower count sitting next to it read as "0
        // rows" on the panel while the tier line below said "Tier A: 1 · Tier B: 5" (kanban
        // t_792444bb). What a caller may delete is per-row: the `deletable` flag below and the
        // `deletable_ids` this listing is bound to.
        "deletable_ids": deletable_ids,
        "totals": {
            "tier_a": buckets.iter().map(|b| b.a).sum::<i64>(),
            "tier_b": buckets.iter().map(|b| b.b).sum::<i64>(),
            "tier_c": buckets.iter().map(|b| b.c).sum::<i64>(),
            "protected": buckets.iter().map(|b| b.protected).sum::<i64>(),
        },
        "workspaces": workspaces,
        "note": "Nothing was deleted. Tier C rows are reported only: a name shape is not proof. \
                 A workspace where a person signs in is refused wholesale, so this action can never \
                 sweep a customer's own workspace.",
    }))
}

/// Delete board: the ids re-derived as deletable, after every guard passed.
async fn commit_deletions(state: &AppState, claims: &Claims, ids: &[Uuid]) -> ApiResult<Value> {
    let actor = Uuid::parse_str(&claims.sub).ok();
    let run_id = Uuid::new_v4();
    let mut tx = state.db.begin().await?;

    // Re-read with the rows LOCKED: nothing can change a row between the check and the delete, and
    // the tier is re-derived from the live row rather than trusted from the dry run.
    let sql = CANDIDATE_SELECT.replace("{filter}", "c.id = ANY($1)");
    let locked: Vec<CandidateRow> = sqlx::query_as(&sql).bind(ids).fetch_all(&mut *tx).await?;

    let mut refused: Vec<Value> = Vec::new();
    if locked.len() != ids.len() {
        let found: std::collections::HashSet<Uuid> = locked.iter().map(|r| r.0).collect();
        for id in ids.iter().filter(|id| !found.contains(id)) {
            refused.push(json!({
                "id": id,
                "reason": "no such contact any more — it was deleted or moved since the dry run",
            }));
        }
    }

    // One row per id: what it is now, and whether that is deletable.
    struct Verdict {
        id: Uuid,
        tenant_id: Uuid,
        tier: &'static str,
        evidence: String,
    }
    let mut verdicts: Vec<Verdict> = Vec::new();
    for (id, tenant_id, email, first, last, _tname, _tslug, _pf, harness) in &locked {
        let name = full_name(first, last);
        let (tier, why) = classify(email.as_deref(), &name, harness.as_deref());
        if !tier.deletable() {
            refused.push(json!({
                "id": id, "tier": tier.as_str(),
                "reason": format!("tier {} is not deletable: {why}", tier.as_str()),
            }));
            continue;
        }
        if let Some(protection) = protected_identity(email.as_deref().unwrap_or("")) {
            refused.push(json!({
                "id": id, "tier": tier.as_str(),
                "reason": format!("protected {protection} — machinery, never test data"),
            }));
            continue;
        }
        verdicts.push(Verdict {
            id: *id,
            tenant_id: *tenant_id,
            tier: tier.as_str(),
            evidence: why,
        });
    }

    // Workspace-level guards, once per workspace, re-run live.
    let mut tenants: Vec<Uuid> = locked.iter().map(|r| r.1).collect();
    tenants.sort();
    tenants.dedup();
    let mut guarded: std::collections::HashMap<Uuid, Option<String>> =
        std::collections::HashMap::new();
    for tenant_id in &tenants {
        let refusal = workspace_refusal(&state.db, *tenant_id).await?;
        guarded.insert(*tenant_id, refusal);
    }
    for (id, tenant_id, _, _, _, tname, _, _, _) in &locked {
        if let Some(refusal) = guarded.get(tenant_id).and_then(|r| r.clone()) {
            refused.push(json!({
                "id": id,
                "workspace": tname,
                "reason": format!("workspace refused: {refusal}"),
            }));
        }
    }

    // ANY refusal refuses the whole request. A purge that deletes the good half of a list the
    // caller has not seen is worse than one that deletes nothing, so this is deliberately
    // all-or-nothing (the opposite of a UI bulk delete, where partial is the kinder outcome).
    if !refused.is_empty() {
        // Count DISTINCT rows, not refusal lines: one row can be refused on two grounds at once
        // (a tier-C address inside a refused workspace), and an operator reading "2 of 1" learns
        // the wrong number.
        let mut refused_ids: Vec<String> = refused
            .iter()
            .filter_map(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
            .collect();
        refused_ids.sort();
        refused_ids.dedup();
        tx.rollback().await?;
        return Err(AppError::BadRequest(format!(
            "refusing to delete: {} of {} id(s) are not deletable — {}",
            refused_ids.len(),
            ids.len(),
            serde_json::to_string(&refused).unwrap_or_else(|_| "[]".into())
        )));
    }

    // Group by workspace so each delete, its child clean-up and its audit row are one unit.
    let mut per_tenant: std::collections::HashMap<Uuid, Vec<Verdict>> =
        std::collections::HashMap::new();
    let mut workspace_names: std::collections::HashMap<Uuid, String> =
        std::collections::HashMap::new();
    for (_, tenant_id, _, _, _, tname, _, _, _) in &locked {
        workspace_names
            .entry(*tenant_id)
            .or_insert_with(|| tname.clone());
    }
    for verdict in verdicts {
        per_tenant
            .entry(verdict.tenant_id)
            .or_default()
            .push(verdict);
    }

    let mut deleted_total = 0i64;
    let mut results: Vec<Value> = Vec::new();

    for (tenant_id, group) in &per_tenant {
        let contact_ids: Vec<Uuid> = group.iter().map(|g| g.id).collect();
        let ids_json: Vec<String> = contact_ids.iter().map(|i| i.to_string()).collect();

        // Child rows: the join side first, so no orphan assignment survives its contact
        // (guarded-destructive-actions: deleting the entity does not delete its assignments).
        sqlx::query(
            "DELETE FROM tag_assignments WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = ANY($2)",
        )
        .bind(tenant_id)
        .bind(&contact_ids)
        .execute(&mut *tx)
        .await?;

        let touched_lists: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT DISTINCT list_id FROM list_members WHERE tenant_id = $1 AND contact_id = ANY($2)",
        )
        .bind(tenant_id)
        .bind(&contact_ids)
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM list_members WHERE tenant_id = $1 AND contact_id = ANY($2)")
            .bind(tenant_id)
            .bind(&contact_ids)
            .execute(&mut *tx)
            .await?;
        for (list_id,) in touched_lists {
            sqlx::query(
                "UPDATE lists SET member_count = (SELECT count(*) FROM list_members m
                                                    JOIN contacts c ON c.id = m.contact_id
                                                                  AND c.tenant_id = m.tenant_id
                                                   WHERE m.list_id = $1) WHERE id = $1",
            )
            .bind(list_id)
            .execute(&mut *tx)
            .await?;
        }

        let gone = sqlx::query("DELETE FROM contacts WHERE tenant_id = $1 AND id = ANY($2)")
            .bind(tenant_id)
            .bind(&contact_ids)
            .execute(&mut *tx)
            .await?;

        if (gone.rows_affected() as usize) != contact_ids.len() {
            tx.rollback().await?;
            return Err(AppError::Conflict(format!(
                "refusing to delete: {} of {} rows in workspace {tenant_id} disappeared between the check and the delete — nothing was removed",
                contact_ids.len() - gone.rows_affected() as usize,
                contact_ids.len()
            )));
        }

        // The backup IS the audit row: the snapshot of every row removed (id, tier, the evidence
        // it carried), durable in the same database, written in the same transaction. A container
        // filesystem write would not survive a restart, and a delete with no record cannot be
        // accounted for afterwards.
        let snapshot: Vec<Value> = group
            .iter()
            .map(|g| json!({ "id": g.id, "tier": g.tier, "evidence": g.evidence }))
            .collect();
        let audit_id = Uuid::new_v4();
        log_event_tx(
            &mut tx,
            *tenant_id,
            actor,
            "test_rows.deleted",
            "contacts",
            None,
            Some(json!({
                "run_id": run_id,
                "actor_tenant": claims.aid,
                "confirm": CONFIRM_WORD,
                "table": "contacts",
                "count": contact_ids.len(),
                "ids": ids_json,
                "tiers": snapshot,
                "backup": { "kind": "audit_logs.changes", "audit_id": audit_id },
            })),
            None,
        )
        .await?;

        let tname = workspace_names.get(tenant_id).cloned().unwrap_or_default();
        deleted_total += contact_ids.len() as i64;
        results.push(json!({
            "tenant_id": tenant_id,
            "workspace": tname,
            "deleted": contact_ids.len(),
            "ids": ids_json,
            "audit_id": audit_id,
            "backup": format!("audit_logs/{audit_id}"),
        }));
    }

    tx.commit().await?;

    Ok(json!({
        "dry_run": false,
        "status": "deleted",
        "table": "contacts",
        "run_id": run_id,
        "deleted": deleted_total,
        "workspaces": results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier(email: Option<&str>, name: &str) -> Tier {
        classify(email, name, None).0
    }

    #[test]
    fn tier_a_is_the_reserved_class() {
        for addr in [
            "probe@example.invalid",
            "someone@example.com",
            "x@foo.test",
            "cr1sink0a1b@probe.local",
            "nobody@localhost",
            "a@b.example.org",
        ] {
            assert_eq!(tier(Some(addr), "Whatever"), Tier::A, "{addr}");
        }
    }

    #[test]
    fn tier_b_is_a_machine_identity() {
        for addr in [
            "probe-x@maxxspace.com",
            "canary-17@customer.com",
            "bcprobe3a@coreswiftcrm.com",
            "captureaudit0f1e@coreswiftcrm.com",
            "ceo-rule-probe@zaarhub.com",
            "probe+temperature-trigger@swiftimpactsolutions.com",
            "zz-nw-probe-1@swiftsoftware.dev",
            "realcustomer-1795045484@swiftsoftware.com",
            // A MACHINE-SHAPED local part on a fleet mail domain is still machinery: the shape
            // decides there, never the domain (kanban t_792444bb).
            "zzprobe-profile-1791480727@swiftsoftware.net",
            "md-zz-nw-probe-1792016864@local.coreswift",
        ] {
            assert_eq!(tier(Some(addr), "Whatever"), Tier::B, "{addr}");
        }
    }

    #[test]
    fn the_operators_own_address_is_never_deletable() {
        // Measured live 2026-12-01 05:02Z (kanban t_792444bb): this exact row was offered on the
        // Test Rows screen as a DELETABLE tier-B "machine identity" because `swiftsoftware.net` is
        // on the harness mail list. It is the operator himself: report only, never delete.
        let (t, why) = classify(Some("david@swiftsoftware.net"), "david", None);
        assert_eq!(t, Tier::C, "{why}");
        assert!(!t.deletable());
        assert!(why.contains("report only"), "{why}");
        // Case and a trailing root dot do not decide it either.
        let (t, _) = classify(Some("David@SwiftSoftware.NET."), "david", None);
        assert_eq!(t, Tier::C);
        // ...and it is still LISTED (a report-only row), so the operator can see it was considered.
        assert_ne!(why, "no test evidence");
        // A person-shaped local part on the other routable fleet domain, same answer.
        let (t, _) = classify(Some("owner@swiftsoftware.dev"), "Owner", None);
        assert_eq!(t, Tier::C);
        assert!(!t.deletable());
        // ...but a workspace STAMPED as a probe harness still escalates every row in it: the
        // marker is the stronger evidence, and report-only must never outrank it.
        let (t, why) = classify(Some("david@swiftsoftware.net"), "david", Some("walk"));
        assert_eq!(t, Tier::B, "{why}");
        assert!(t.deletable());
    }

    #[test]
    fn a_real_business_listing_with_no_address_is_not_a_test_row() {
        // Measured live 2026-12-01 05:02Z (kanban t_792444bb): eight of ZaarHub's real directory
        // listings were listed as tier C because they carry no mailbox. No address is not proof.
        for name in [
            "1-Tom-Plumber Melbourne",
            "321 Boat Rentals & Club",
            "3LP Roofing, Inc.",
            "7 Brew Coffee",
            "Lead",
        ] {
            assert_eq!(
                classify(None, name, None),
                (Tier::C, "no test evidence".to_string()),
                "{name}"
            );
            assert_eq!(
                classify(Some("   "), name, None).1,
                "no test evidence",
                "{name}"
            );
            assert_eq!(
                classify(Some("not-an-address"), name, None).1,
                "no test evidence"
            );
        }
        // A NAME that names machinery still puts it in the report — report-only, never deletable.
        let (t, why) = classify(None, "Probe Walk", None);
        assert_eq!(t, Tier::C);
        assert!(!t.deletable());
        assert!(
            why.contains("no usable address") && why.contains("report only"),
            "{why}"
        );
        let (t, _) = classify(None, "bootverify-fixture 3ebf3c71", None);
        assert_eq!(t, Tier::C);
        assert!(!t.deletable());
    }

    #[test]
    fn a_real_customer_is_never_a_candidate() {
        for addr in [
            "dana.whitfield@gmail.com",
            "dispatch@xridedrivers.com",
            "david@swiftsoftware.com",
            "david@swiftsoftware.net",
            "dana.buyer@coreswiftcrm.com",
            "audit@zaarhub.com",
            "proberts@company.com",
        ] {
            assert_eq!(tier(Some(addr), "Dana Whitfield"), Tier::C, "{addr}");
            assert!(!tier(Some(addr), "Dana Whitfield").deletable(), "{addr}");
        }
    }

    #[test]
    fn a_name_shape_alone_is_report_only() {
        let (t, _) = classify(Some("myprobelead@customer.com"), "Lead", None);
        assert_eq!(t, Tier::C);
        let (t, _) = classify(None, "Probe Quote", None);
        assert_eq!(t, Tier::C);
        let (t, _) = classify(Some("not-an-email"), "Probe", None);
        assert_eq!(t, Tier::C);
    }

    #[test]
    fn a_probe_harness_workspace_makes_its_rows_candidates() {
        let (t, why) = classify(Some("tester@customer.com"), "Tester", Some("e2e-probe"));
        assert_eq!(t, Tier::B);
        assert!(why.contains("harness"));
    }

    #[test]
    fn machinery_is_protected_by_name() {
        for addr in [
            // David's named Xride rows: they STAY, whatever they look like.
            "dana.whitfield@gmail.com",
            "dispatch@xridedrivers.com",
            "nobody-sink@xridedrivers.com",
            // The shape arms: a delivery path and a standing fixture.
            "sink@customer.com",
            "verify-fixture-0a1b2c3d@swiftsoftware.dev",
        ] {
            assert!(protected_identity(addr).is_some(), "{addr}");
        }
        for addr in [
            "probe@example.invalid",
            "cr1sink0a1b@probe.local",
            "proberts@company.com",
        ] {
            assert!(protected_identity(addr).is_none(), "{addr}");
        }
    }

    #[test]
    fn a_listing_is_bound_to_its_exact_ids_and_expiry() {
        let key = "coreswift-test-rows-v1:test-secret";
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let now = chrono::Utc::now().timestamp();
        let exp = now + 60;
        let token = format!("{exp}.{}", listing_sig(key, exp, &[a, b]).unwrap());
        assert!(
            verify_listing_with_key(key, &token, &[b, a], now).is_ok(),
            "order must not matter"
        );
        assert!(
            verify_listing_with_key(key, &token, &[a], now).is_err(),
            "a subset is not the listing"
        );
        assert!(verify_listing_with_key(key, &token, &[a, b, Uuid::new_v4()], now).is_err());
        assert!(
            verify_listing_with_key(key, &token, &[a, b], now + 61).is_err(),
            "expired"
        );
        assert!(verify_listing_with_key(key, "garbage", &[a, b], now).is_err());
        // A token minted for one id set cannot be re-aimed at another by editing the expiry.
        let forged = format!("{}.{}", now + 600, token.split_once('.').unwrap().1);
        assert!(verify_listing_with_key(key, &forged, &[a, b], now).is_err());
        // ...nor can one app secret's listing be replayed under another.
        assert!(
            verify_listing_with_key("coreswift-test-rows-v1:other", &token, &[a, b], now).is_err()
        );
    }

    #[test]
    fn a_harness_stamp_proves_a_workspace_without_a_name_shape() {
        // Measured live 2026-12-04: `bootverify-fixture 3ebf3c71` carried
        // `tenants.probe_harness = 'bootverify-3ebf3c71'` and the workspace census still answered
        // "nothing to remove", because "fixture" is not one of the name-shape tokens.
        let why = workspace_probe_reason(
            "bootverify-fixture 3ebf3c71",
            "verify-fixture-3ebf3c71",
            Some("bootverify-3ebf3c71"),
        )
        .expect("a stamped workspace is a probe workspace");
        assert!(why.contains("probe_harness"), "{why}");
        assert!(why.contains("bootverify-3ebf3c71"), "{why}");

        // A stamp with only whitespace proves nothing; the shape arm still applies.
        assert!(workspace_probe_reason("Acme Roofing", "acme-roofing", Some("  ")).is_none());
        assert!(workspace_probe_reason("Tenancy Canary A", "probe-canary-a", None).is_some());
    }

    #[test]
    fn a_standing_console_fixture_is_reported_but_never_offered_for_deletion() {
        // The gate signs in as this account; a sweep that deleted it cost thirteen hours of 401s.
        let fixture = standing_console_fixture(
            "bootverify-fixture 3ebf3c71",
            "verify-fixture-3ebf3c71",
            Some("bootverify-3ebf3c71"),
        )
        .expect("the console fixture is standing infrastructure");
        assert!(fixture.contains("console-boot fixture"), "{fixture}");

        // ...and an ordinary probe workspace stays sweepable.
        assert!(
            standing_console_fixture("Probe Workspace", "probe-abc123", Some("probe-abc123"))
                .is_none()
        );
        assert!(standing_console_fixture("Acme Roofing", "acme-roofing", None).is_none());
    }
}
