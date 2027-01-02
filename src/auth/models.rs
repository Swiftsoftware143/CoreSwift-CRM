//! Auth models: TeamMember, Account, Claims, TokenResponse, and request/response types.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

/// JWT claims struct stored in access/refresh tokens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Team member ID (subject)
    pub sub: String,
    /// Account ID (formerly tenant_id)
    pub aid: String,
    /// Role within their account: account_owner | admin | member
    pub role: String,
    /// The workspace this session is currently working in (`workspaces.id`). `None` on a token
    /// minted before the switcher shipped, or on an impersonation token — such a session resolves
    /// its workspace to the account's default at the door that needs it. This is what the switcher
    /// changes: switching re-mints the session with this set, so the WORK the console shows follows
    /// the workspace while the SETTINGS stay at the account (`aid`).
    #[serde(default)]
    pub wsid: Option<String>,
    /// A NARROW PURPOSE a token was minted for, when it is not a console session (kanban
    /// t_dc73741d). Today the only value is `"booking"`: the credential the public booking page holds
    /// after a visitor signs in or creates a free account there — it proves who they are for THAT
    /// page's own doors and nothing else. A token carrying a scope is REFUSED by `verify_token`
    /// (every console route, refresh, MCP and agent door), so it can never be replayed as a session.
    /// Absent on every session token, so nothing else changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Expiration timestamp (UTC epoch seconds)
    pub exp: usize,
    /// Issued at timestamp (UTC epoch seconds)
    pub iat: usize,
    /// Audience
    pub aud: Option<String>,
    /// Issuer
    pub iss: Option<String>,
}

/// TeamMember model — database row (from `users` table).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TeamMember {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub email: String,
    pub password_hash: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Own account details (migration 118). Decoded only from `SELECT *`/`RETURNING *` on `users`,
    /// so a query that returns an explicit column SUBSET of this model must now name these too.
    pub username: Option<String>,
    pub company: Option<String>,
    /// Where the user's own profile picture is served from, or NULL when none was uploaded.
    pub avatar_url: Option<String>,
}

/// TeamMember response sent to clients (excludes password_hash).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamMemberResponse {
    pub id: Uuid,
    pub account_id: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// The signed-in user's company / username / picture, so the shell's header chip can paint the
    /// real thing on the FIRST login response instead of only after the Profile screen is opened.
    pub username: Option<String>,
    pub company: Option<String>,
    pub avatar_url: Option<String>,
}

impl From<TeamMember> for TeamMemberResponse {
    fn from(u: TeamMember) -> Self {
        Self {
            id: u.id,
            account_id: u.tenant_id,
            email: u.email,
            name: u.name,
            role: u.role,
            is_active: u.is_active,
            last_login_at: u.last_login_at,
            created_at: u.created_at,
            username: u.username,
            company: u.company,
            avatar_url: u.avatar_url,
        }
    }
}

/// The auth payload's `team_member`, with the session's RESOLVED platform authority merged in.
///
/// `platform_admin` is deliberately NOT a field of `TeamMember`/`TeamMemberResponse`: `TeamMember`
/// is a `sqlx::FromRow` over `SELECT *` on `users`, so a field added there makes every other query
/// that decodes it fail (and every `TeamMemberResponse::from` site have to invent a value). The
/// flag is a property of the SESSION — resolved from `users.is_platform_admin` by token subject on
/// every request (`crate::auth::platform_admin`) — not of the row, so it is merged into the
/// serialized object, which is exactly where the SPA reads it (`STATE.user`, taken from
/// `data.team_member`).
pub fn team_member_payload(
    user: TeamMember,
    platform_admin: bool,
    account_name: Option<&str>,
    is_agency: bool,
) -> Value {
    let mut body = serde_json::to_value(TeamMemberResponse::from(user))
        .unwrap_or_else(|_| Value::Object(Map::new()));
    if let Some(obj) = body.as_object_mut() {
        obj.insert("platform_admin".to_string(), Value::Bool(platform_admin));
        // THE AGENCY FLAG (kanban t_000d7e38): tenants.is_agency opens the in-app Agency tab for
        // the ONE account that runs it (SwiftImpact Solutions). The console hides the nav entry
        // for every other workspace from this answer; the server refuses them regardless.
        obj.insert("is_agency".to_string(), Value::Bool(is_agency));
        // THE ACCOUNT'S OWN NAME (kanban cron 2026-12-07). The console has always read
        // `user.account_name` (core.js/billing.js build the operator-facing plan-request note from
        // `user.company || user.account_name`), but no auth payload ever carried the field — so a
        // request filed by a customer who left the optional Company blank reached the operator's
        // queue and alert mail as "Workspace: (unnamed)" while the account had a perfectly good
        // name. Resolved from `tenants.name` by the caller (the tenant is the ACCOUNT in this app);
        // omitted entirely when the row is gone, so a stale session keeps its old shape.
        if let Some(name) = account_name {
            obj.insert("account_name".to_string(), Value::String(name.to_string()));
        }
    }
    body
}

/// Token response sent after login/register.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: i64,
    /// Serialized team member + the resolved `platform_admin` flag (see `team_member_payload`).
    pub team_member: Value,
    /// The same resolved value at the top level, for clients that read the payload rather than
    /// the team member. `false` unless the DATABASE says otherwise.
    pub platform_admin: bool,
}

/// Register request body.
/// Every person who signs up gets their own account (separate tenant in DB).
/// Team members can join an existing account via invite.
/// Pass account_name and account_slug to customize the account name,
/// or pass invite_token to join an existing account via invite.
/// Both are OPTIONAL and judged independently: a field that is absent — or present but blank
/// (`"   "`) — is not a customisation, and that half falls back to the auto-derived value
/// (`"<name>'s Workspace"` / a slug from the address) rather than being stored verbatim, which is
/// how a whitespace-only `account_name` used to become a blank workspace label in the tenant list
/// (kanban t_2e40c9a5).
#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    /// NOT part of sign-up (David, 2026-12-14; fleet rule bus seq 5597). Sign-up collects name,
    /// email and workspace only; a non-empty value here is refused in words rather than honoured —
    /// the customer chooses their own password through the single-use link the server emails.
    #[serde(default)]
    pub password: String,
    pub account_name: Option<String>,
    pub account_slug: Option<String>,
    pub invite_token: Option<String>,
    /// OPTIONAL: the plan the visitor asked for, carried through the sign-up doors as `?plan=<slug>`
    /// (kanban t_71a3a39f). Before this, a visitor who picked a paid plan and created an account got
    /// the free workspace and the pick evaporated: no operator ever learned what they asked for. A
    /// slug that names no plan ON SALE is not an error — the account is real by then — it files
    /// nothing and the log line names the slug. `free` is where every account starts, so asking for
    /// it is not an ask.
    #[serde(default)]
    pub plan_slug: Option<String>,
    /// OPTIONAL: the billing interval the visitor picked beside that plan — the in-app plans screen
    /// offers a monthly and a yearly interval, and until now nothing carried that word through
    /// sign-up, so the request the operator seats was ALWAYS monthly. The same defect the `plan_slug`
    /// field above closed, one field down: the buyer's pick evaporated and a yearly buyer would be
    /// seated on the monthly price. `monthly`/`yearly` are the only accepted words (the signed-in
    /// door refuses anything else); an unrecognised value is not folded to a guess — the request is
    /// filed with no interval rather than inventing one.
    #[serde(default)]
    pub billing_cycle: Option<String>,
    /// OPTIONAL: "What kind of business is this?" at signup (kanban t_57952d51) — a pack code from
    /// the catalogue (`courier`, `dental`, `moving`). When set, the pack (one pipeline, tags, a
    /// service list without prices, draft emails and draft automations) is loaded before the
    /// response returns. Blank/absent loads nothing.
    #[serde(default)]
    pub industry_pack: Option<String>,
}

/// Register response with account info included.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterResponse {
    /// Always empty on this door (no auto-login, fleet rule 2026-12-14): the account holds no
    /// password until the customer spends the single-use link in their inbox, so sign-up returns
    /// no usable session. The fields stay in the JSON shape for older callers.
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub team_member: Value,
    pub account: AccountResponse,
    pub next_steps: Vec<String>,
    /// The resolved platform authority for this session (see `team_member_payload`).
    pub platform_admin: bool,
    /// Did the set-password LINK mail actually leave? `false` means this account exists with no
    /// usable password AND no delivered link — a send failure, or an address the sender withholds.
    /// The signup page uses it to say so plainly and to point at "Forgot password?" rather than
    /// promising an inbox that stays empty.
    pub credentials_emailed: bool,
    /// The API key minted INSIDE the signup transaction (kanban t_7863696b): `{id, name, prefix,
    /// key}`. Every account is provisioned with one; the plaintext is also sealed at rest, so the
    /// page can show it now and the customer can view/copy it again in Settings at any time.
    pub api_key: Value,
    /// The tier this signup asked for, when `plan_slug` named a plan on sale (kanban t_71a3a39f):
    /// `{plan_slug, plan_name, ticket_id, status}` where status is `filed` on the press that wrote
    /// the request and `existing` when an open request for the same tier was already on the
    /// operator's queue. `null` means nothing was asked for (or the slug named nothing on sale), so
    /// the page must not claim a request was passed on.
    pub plan_request: Value,
    /// The industry pack loaded at signup (kanban t_57952d51): the load answer, or `null` when the
    /// visitor did not pick a business type. `null` never means "silently failed" — a load failure
    /// answers `{loaded:false, error:…}` here and is logged.
    pub industry_pack: Value,
}

/// Account info for response (from `tenants` table).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountResponse {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    /// Mirrors `Account.is_active`: `tenants.is_active` is NULLABLE, so a NULL tenant is reported
    /// as JSON null (unknown) rather than being invented as `true`.
    pub is_active: Option<bool>,
}

/// Login request body.
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// Refresh token request body.
#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

/// Account model reference for auth handlers (from `tenants` table).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub is_active: bool,
}

/// Create invite request.
#[derive(Debug, Deserialize)]
pub struct CreateInviteRequest {
    pub role: String, // "admin" | "member"
}

/// Helper to extract claims from an Authorization header in a handler
/// that doesn't use the extension extractor (e.g. /me, /logout).
pub fn extract_claims_from_request(
    request: &axum::extract::Request,
    secret: &str,
) -> Result<Claims, crate::errors::AppError> {
    let auth_header = request
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or(crate::errors::AppError::Unauthorized)?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .ok_or(crate::errors::AppError::Unauthorized)?;

    use crate::auth::middleware;
    middleware::verify_token(token, secret)
}
