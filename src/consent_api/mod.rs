//! CoreSwift's named API door for the shared consent, suppression and identity service
//! (card t_fae4f6a9, AMENDMENT TO SEQ 12757 — the API door of the four-door bar).
//!
//! Every operation the consent service exposes to a product has ONE named route here, under
//! `/api/consent/**`, calling the service's documented `/v1/**` endpoint with THIS account's own
//! credential. One credential per account (`consent_layer_credentials`, sealed), resolved from the
//! caller's credential — a tenant id in the request body is refused, never obeyed.
//!
//! Two credentials reach this router, and the caller's role follows the credential:
//!
//! * a console session (`Claims`): the account's owner/admin acts as `Admin`, a member as `Operator`;
//! * an issued `csk_` key: `read_only` is a `Viewer`, a workspace key is an `Operator`, and a key
//!   whose creator is a platform administrator is `Admin`.
//!
//! Role gates, per capability (same table the console and the MCP door use):
//!
//! * `Viewer`    — searches, permission summary, timeline, decision lookup.
//! * `Operator`  — identity resolve/link/unlink, consent/suppression/engagement events, contact
//!                 checks (single + batch), warm eligibility, match review request/list/dismiss,
//!                 import dry-run/report, erasure REQUEST.
//! * `Admin`     — merge, split, export, legal hold + release, erasure APPROVAL, and the manual
//!                 suppression LIFT (`action: "unsuppressed"` on the suppression-events route —
//!                 the same endpoint that records an opt-out, gated here before it is forwarded).
//!
//! Fail closed: no credential for this account → 503 `consent_not_enabled`; the service unreachable
//! or refusing this account's credential → 503 `consent_unavailable`; an error is never a send and
//! never an allow. The account's service token is never returned, logged, or echoed.

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::AppState;

/// What a caller may do, in the consent service's own three-role vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentRole {
    Viewer,
    Operator,
    Admin,
}

impl ConsentRole {
    fn allows(self, min: ConsentRole) -> bool {
        matches!(
            (self, min),
            (ConsentRole::Admin, _)
                | (
                    ConsentRole::Operator,
                    ConsentRole::Operator | ConsentRole::Viewer
                )
                | (ConsentRole::Viewer, ConsentRole::Viewer)
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ConsentRole::Viewer => "viewer",
            ConsentRole::Operator => "operator",
            ConsentRole::Admin => "admin",
        }
    }
}

/// The caller, as resolved from the real credential (never from the body).
#[derive(Debug, Clone)]
pub struct Actor {
    pub tenant_id: Uuid,
    pub role: ConsentRole,
    pub subject: String,
}

/// One named operation: the route CoreSwift mounts, the consent-service endpoint it calls, and
/// the minimum role.
#[derive(Debug, Clone, Copy)]
pub struct RouteDef {
    pub method: &'static str,
    /// Under `/api/consent` — axum `:param` syntax.
    pub path: &'static str,
    /// The consent-service `/v1` template, same param names.
    pub upstream: &'static str,
    pub min: ConsentRole,
}

use ConsentRole::{Admin, Operator, Viewer};

/// THE TABLE. Every row is a named route, a documented service endpoint and a role gate.
pub const ROUTES: &[RouteDef] = &[
    RouteDef {
        method: "POST",
        path: "/identities/resolve",
        upstream: "/v1/identities/resolve",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/identities/search",
        upstream: "/v1/identities/search",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/identities/merge",
        upstream: "/v1/identities/merge",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/split",
        upstream: "/v1/identities/:id/split",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/identifiers",
        upstream: "/v1/identities/:id/identifiers",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/identifiers/:identifier_id/unlink",
        upstream: "/v1/identities/:id/identifiers/:identifier_id/unlink",
        min: Operator,
    },
    RouteDef {
        method: "GET",
        path: "/identities/:id/permissions",
        upstream: "/v1/identities/:id/permissions",
        min: Viewer,
    },
    RouteDef {
        method: "GET",
        path: "/identities/:id/events",
        upstream: "/v1/identities/:id/events",
        min: Viewer,
    },
    RouteDef {
        method: "GET",
        path: "/identities/:id/warm-eligibility",
        upstream: "/v1/identities/:id/warm-eligibility",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/export",
        upstream: "/v1/identities/:id/export",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/legal-holds",
        upstream: "/v1/identities/:id/legal-holds",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/identities/:id/erasure-requests",
        upstream: "/v1/identities/:id/erasure-requests",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/legal-holds/:id/release",
        upstream: "/v1/legal-holds/:id/release",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/erasure-requests/:id/approve",
        upstream: "/v1/erasure-requests/:id/approve",
        min: Admin,
    },
    RouteDef {
        method: "POST",
        path: "/events/consent",
        upstream: "/v1/consent-events",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/events/suppression",
        upstream: "/v1/suppression-events",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/events/engagement",
        upstream: "/v1/engagement-events",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/checks",
        upstream: "/v1/contact-checks",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/checks/batch",
        upstream: "/v1/contact-checks/batch",
        min: Operator,
    },
    RouteDef {
        method: "GET",
        path: "/checks/:id",
        upstream: "/v1/contact-checks/:id",
        min: Viewer,
    },
    RouteDef {
        method: "GET",
        path: "/match-reviews",
        upstream: "/v1/match-reviews",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/match-reviews",
        upstream: "/v1/match-reviews",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/match-reviews/:id/dismiss",
        upstream: "/v1/match-reviews/:id/dismiss",
        min: Operator,
    },
    RouteDef {
        method: "POST",
        path: "/imports",
        upstream: "/v1/imports",
        min: Operator,
    },
    RouteDef {
        method: "GET",
        path: "/imports/:id",
        upstream: "/v1/imports/:id",
        min: Operator,
    },
];

/// Why a consent call could not be answered. Each arm has ONE sentence the caller sees.
#[derive(Debug, Clone)]
pub enum CallError {
    /// The caller's role is below the route's gate — or below the suppression-lift gate.
    Forbidden(String),
    /// The request named a tenant in its body, or was otherwise malformed at this door.
    BadRequest(String),
    /// This account has no consent-layer credential (not provisioned): fail closed.
    NotEnabled,
    /// The service could not be reached, answered unreadably, or refused this account's
    /// credential: fail closed.
    Unavailable(String),
}

impl CallError {
    fn message(&self) -> (&'static str, String, bool) {
        match self {
            CallError::Forbidden(m) => ("forbidden", m.clone(), false),
            CallError::BadRequest(m) => ("invalid_request", m.clone(), false),
            CallError::NotEnabled => (
                "consent_not_enabled",
                "The consent layer is not switched on for this account yet, so nothing was checked \
                 or changed. An operator has to connect this account to the consent service first."
                    .to_string(),
                false,
            ),
            CallError::Unavailable(why) => (
                "consent_unavailable",
                format!(
                    "The consent service could not be reached or refused this account's \
                     credential, so the request was refused (fail closed): {why}"
                ),
                true,
            ),
        }
    }
}

/// Look a concrete `/api/consent` path + method up in [`ROUTES`] and return its definition plus
/// the `:param` values in template order.
pub fn match_route(
    method: &str,
    concrete: &str,
) -> Option<(&'static RouteDef, Vec<(&'static str, String)>)> {
    let path = concrete.trim_end_matches('/');
    for def in ROUTES {
        if !def.method.eq_ignore_ascii_case(method) {
            continue;
        }
        if let Some(params) = match_template(def.path, path) {
            return Some((def, params));
        }
    }
    None
}

fn match_template(template: &'static str, concrete: &str) -> Option<Vec<(&'static str, String)>> {
    let want: Vec<&'static str> = template.split('/').filter(|s| !s.is_empty()).collect();
    let got: Vec<&str> = concrete.split('/').filter(|s| !s.is_empty()).collect();
    if want.len() != got.len() {
        return None;
    }
    let mut params: Vec<(&'static str, String)> = Vec::new();
    for (w, g) in want.iter().zip(got.iter()) {
        if let Some(name) = w.strip_prefix(':') {
            if g.is_empty() {
                return None;
            }
            params.push((name, (*g).to_string()));
        } else if w != g {
            return None;
        }
    }
    Some(params)
}

/// Fill the upstream template's `:params` from the concrete values. Percent-encodes nothing: the
/// values are uuid/token segments from the caller's own path and are validated to be
/// ASCII-unreserved here so a segment can never escape the path.
pub fn build_upstream(
    def: &RouteDef,
    params: &[(&'static str, String)],
) -> Result<String, CallError> {
    let mut out = def.upstream.to_string();
    // LONGEST NAME FIRST: `:id` is a prefix of `:identifier_id`, so replacing `:id` first would
    // turn `/identifiers/:identifier_id/unlink` into `/identifiers/<value>entifier_id/unlink`.
    let mut ordered: Vec<&(&'static str, String)> = params.iter().collect();
    ordered.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    for (name, value) in ordered {
        if value.is_empty()
            || !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '+'))
        {
            return Err(CallError::BadRequest(format!(
                "the path segment for {name} is not a valid id"
            )));
        }
        out = out.replace(&format!(":{name}"), value);
    }
    Ok(out)
}

/// A body may never name a tenant: the tenant comes from the caller's credential.
pub fn reject_tenant_in_body(body: &Value) -> Result<(), CallError> {
    if let Some(obj) = body.as_object() {
        for key in [
            "tenant_id",
            "tenant",
            "account_id",
            "account",
            "aid",
            "workspace_id",
        ] {
            if obj.contains_key(key) {
                return Err(CallError::BadRequest(format!(
                    "the body may not name a {key} — the account comes from the credential"
                )));
            }
        }
    }
    Ok(())
}

/// Does this call need the administrator gate beyond its route's minimum role?
///
/// A manual suppression LIFT rides the same `events/suppression` endpoint as an opt-out
/// (`action: "unsuppressed"`); the service refuses it for an operator too, and this door refuses
/// it first so the message is the same everywhere.
fn lift_requires_admin(def: &RouteDef, body: Option<&Value>) -> bool {
    def.path == "/events/suppression"
        && body
            .and_then(|b| b.get("event"))
            .and_then(|e| e.get("action"))
            .and_then(Value::as_str)
            == Some("unsuppressed")
}

/// Execute ONE consent operation for a resolved actor.
///
/// Returns the consent service's status code and parsed JSON body on success (2xx or the
/// service's own refusal — 400/403/404/409/422/429 are the caller's answer to act on).
pub async fn run(
    state: &AppState,
    actor: &Actor,
    method: &str,
    path: &str,
    params: &[(&'static str, String)],
    query: Option<&str>,
    body: Option<Value>,
) -> Result<(u16, Value), CallError> {
    let def = ROUTES
        .iter()
        .find(|d| d.path == path && d.method.eq_ignore_ascii_case(method))
        .ok_or_else(|| CallError::BadRequest("no such consent operation".into()))?;
    if !actor.role.allows(def.min) {
        return Err(CallError::Forbidden(format!(
            "this needs the {} role and this credential is {}",
            def.min.as_str(),
            actor.role.as_str()
        )));
    }
    if lift_requires_admin(def, body.as_ref()) && actor.role != ConsentRole::Admin {
        return Err(CallError::Forbidden(
            "lifting a suppression needs the admin role — ask an account administrator".into(),
        ));
    }
    if let Some(b) = &body {
        reject_tenant_in_body(b)?;
    } else if method.eq_ignore_ascii_case("POST") {
        // An empty POST body is the same as `{}` for the service's "no arguments" arms.
    }
    let mut upstream = build_upstream(def, params)?;
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        upstream.push('?');
        upstream.push_str(q);
    }
    let slot = if actor.role == ConsentRole::Admin {
        crate::consent_layer::CredentialSlot::Admin
    } else {
        crate::consent_layer::CredentialSlot::Operator
    };
    let client = crate::consent_layer::client_for_account(&state.db, actor.tenant_id, slot)
        .await
        .ok_or(CallError::NotEnabled)?;
    let empty = json!({});
    let payload = body.as_ref().filter(|b| !b.is_null());
    let body_for_service = match payload {
        Some(b) => Some(b),
        None if method.eq_ignore_ascii_case("POST") => Some(&empty),
        None => None,
    };
    let (status, json) = client
        .call_api(def.method, &upstream, body_for_service)
        .await
        .map_err(CallError::Unavailable)?;
    if status == 401 {
        // OUR credential (not the caller's) was refused by the service.
        return Err(CallError::Unavailable(
            "the account's consent credential was refused".into(),
        ));
    }
    Ok((status, json))
}

/// Resolve the caller from the real credential: session claims first, then an issued key.
async fn actor(
    state: &AppState,
    headers: &HeaderMap,
    claims: Option<&crate::auth::models::Claims>,
) -> Option<Actor> {
    if let Some(c) = claims {
        let tenant_id = Uuid::parse_str(&c.aid).ok()?;
        let role = if crate::auth::middleware::is_account_admin(&c.role) {
            Admin
        } else {
            Operator
        };
        return Some(Actor {
            tenant_id,
            role,
            subject: format!("user:{}", c.sub),
        });
    }
    let (tenant_id, key_id) = crate::external_api::resolve_key(state, headers)
        .await
        .ok()?;
    let row = sqlx::query(
        "SELECT k.api_role,
                coalesce((SELECT u.is_platform_admin FROM users u WHERE u.id = k.user_id), false) AS admin
           FROM personal_api_keys k WHERE k.id = $1",
    )
    .bind(key_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()?;
    use sqlx::Row;
    let api_role: String = row.try_get("api_role").ok()?;
    let platform_admin: bool = row.try_get("admin").unwrap_or(false);
    let role = if api_role == crate::personal_api_keys::ROLE_READ_ONLY {
        Viewer
    } else if platform_admin {
        Admin
    } else {
        Operator
    };
    Some(Actor {
        tenant_id,
        role,
        subject: format!("key:{key_id}"),
    })
}

fn error_response(e: CallError) -> Response {
    let (code, message, retryable) = e.message();
    let status = match e {
        CallError::Forbidden(_) => StatusCode::FORBIDDEN,
        CallError::BadRequest(_) => StatusCode::BAD_REQUEST,
        CallError::NotEnabled | CallError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
    };
    // CoreSwift's own failure shape: a BOOLEAN `error` flag with the plain sentence in `message`
    // (the console reads `message`), plus the stable `code` an integration branches on.
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": true, "code": code, "message": message, "retryable": retryable })),
    )
        .into_response()
}

/// Flatten the consent service's `{"error":{"code","message","retryable"}}` into CoreSwift's own
/// error shape so every caller (console screen, API consumer, MCP tool) reads ONE sentence.
pub fn flatten_error(status: u16, body: &Value) -> Value {
    let nested = body.get("error");
    let code = nested
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| nested.and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| match status {
            400 => "invalid_request".to_string(),
            403 => "forbidden".to_string(),
            404 => "not_found".to_string(),
            409 => "conflict".to_string(),
            422 => "rule_refused".to_string(),
            429 => "rate_limited".to_string(),
            _ => "consent_refused".to_string(),
        });
    let message = nested
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            body.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| nested.and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| {
            match status {
                400 => "The consent service refused the request as malformed.",
                403 => "This credential's role is not allowed to do that.",
                404 => "No such record in this account.",
                409 => "That conflicts with a record already on file.",
                422 => "The consent rules refused that change.",
                429 => "Too many requests — slow down and try again shortly.",
                503 => "The consent service is busy — try again shortly.",
                _ => "The consent service refused the request.",
            }
            .to_string()
        });
    let retryable = nested
        .and_then(|e| e.get("retryable"))
        .and_then(Value::as_bool)
        .unwrap_or(status == 429 || status >= 500);
    json!({ "error": true, "code": code, "message": message, "retryable": retryable })
}

/// The one handler every named route mounts. The route table decides the method, the role gate
/// and the upstream endpoint; this reads the real request and answers.
async fn dispatch(State(state): State<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    let full_path = req
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map(|u| u.path().to_string())
        .unwrap_or_else(|| req.uri().path().to_string());
    let rel = full_path
        .strip_prefix("/api/consent")
        .map(|s| s.to_string())
        .unwrap_or(full_path);
    let query = req.uri().query().map(|q| q.to_string());
    let headers = req.headers().clone();
    let claims = req
        .extensions()
        .get::<crate::auth::models::Claims>()
        .cloned();
    let Some((def, params)) = match_route(method.as_str(), &rel) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": true, "code": "not_found", "message": "No such consent operation.", "retryable": false })),
        )
            .into_response();
    };
    let body_limit = 8 * 1024 * 1024;
    let bytes = match axum::body::to_bytes(req.into_body(), body_limit).await {
        Ok(b) => b,
        Err(_) => {
            return error_response(CallError::BadRequest(
                "the request body could not be read".into(),
            ));
        }
    };
    let body: Option<Value> = if bytes.is_empty() {
        None
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Some(v),
            Err(_) => {
                return error_response(CallError::BadRequest(
                    "the request body is not valid JSON".into(),
                ));
            }
        }
    };
    let Some(actor) = actor(&state, &headers, claims.as_ref()).await else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "error": true, "code": "unauthorized", "message": "Sign in or present an API key.", "retryable": false })),
        )
            .into_response();
    };
    match run(
        &state,
        &actor,
        def.method,
        def.path,
        &params,
        query.as_deref(),
        body,
    )
    .await
    {
        Ok((status, json)) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
            let body = if (200..300).contains(&status) {
                json
            } else {
                flatten_error(status, &json)
            };
            (code, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        Err(e) => error_response(e),
    }
}

/// The router mounted at `/api/consent`. Every path is registered BY NAME and spelled exactly as
/// the route census (`auth::route_policy::tests`) reads it, so a route that is not here is not on
/// the allowlist and a route removed here fails the build.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/identities/resolve", post(dispatch))
        .route("/identities/search", post(dispatch))
        .route("/identities/merge", post(dispatch))
        .route("/identities/:id/split", post(dispatch))
        .route("/identities/:id/identifiers", post(dispatch))
        .route(
            "/identities/:id/identifiers/:identifier_id/unlink",
            post(dispatch),
        )
        .route("/identities/:id/permissions", get(dispatch))
        .route("/identities/:id/events", get(dispatch))
        .route("/identities/:id/warm-eligibility", get(dispatch))
        .route("/identities/:id/export", post(dispatch))
        .route("/identities/:id/legal-holds", post(dispatch))
        .route("/identities/:id/erasure-requests", post(dispatch))
        .route("/legal-holds/:id/release", post(dispatch))
        .route("/erasure-requests/:id/approve", post(dispatch))
        .route("/events/consent", post(dispatch))
        .route("/events/suppression", post(dispatch))
        .route("/events/engagement", post(dispatch))
        .route("/checks", post(dispatch))
        .route("/checks/batch", post(dispatch))
        .route("/checks/:id", get(dispatch))
        .route("/match-reviews", get(dispatch).post(dispatch))
        .route("/match-reviews/:id/dismiss", post(dispatch))
        .route("/imports", post(dispatch))
        .route("/imports/:id", get(dispatch))
        // THE ACCOUNT'S OWN CONNECTION (kanban t_1cddfe59): connect / reconnect with the account's
        // consent-layer admin credential, rotate the working credential, disconnect, and read the
        // state. Not proxied to the service — a local connection operation with its own actor
        // gate inside `run_connection` (read: any member; change: account administrator).
        .route(
            "/connection",
            get(connection_http)
                .put(connection_http)
                .delete(connection_http),
        )
        .route("/connection/rotate", post(connection_http))
        // THE ACCOUNT'S OWN CONSENT WORDING (kanban t_7832c786): the exact sentence shown on the
        // public newsletter page and the lead form, edited in one place, with its capture evidence.
        // Local, not proxied — the wording lives in this app (migrations/396).
        .route("/wording", get(wording_http).put(wording_http))
        .route("/captures", get(wording_http))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::session_claims_if_present,
        ))
        .with_state(state)
}

/// The MCP door's view of the same table: the minimum role for the CoreSwift MCP tool named
/// after an operation, by the same route table (one source of truth).
pub fn role_for(path: &str, method: &str) -> Option<ConsentRole> {
    ROUTES
        .iter()
        .find(|d| d.path == path && d.method.eq_ignore_ascii_case(method))
        .map(|d| d.min)
}

/// The list of named routes, as (method, path, min role) — used by the API reference page and
/// the parity census.
pub fn route_census() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut v: Vec<(&'static str, &'static str, &'static str)> = ROUTES
        .iter()
        .map(|d| (d.method, d.path, d.min.as_str()))
        .collect();
    v.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    v
}

/// Count one role's routes — the parity matrix reads these numbers.
#[cfg(test)]
pub fn count_for(role: ConsentRole) -> usize {
    ROUTES.iter().filter(|d| d.min == role).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_consent_operation_has_one_named_route() {
        assert_eq!(ROUTES.len(), 25, "the consent service's 25 operations");
        let mut seen = std::collections::HashSet::new();
        for d in ROUTES {
            assert!(
                d.path.starts_with('/'),
                "{} must be a path under /api/consent",
                d.path
            );
            assert!(
                d.upstream.starts_with("/v1/"),
                "{} must call a /v1 endpoint",
                d.upstream
            );
            assert!(
                seen.insert((d.method, d.path)),
                "{} {} is listed twice",
                d.method,
                d.path
            );
            assert!(matches!(d.method, "GET" | "POST"));
        }
        assert_eq!(count_for(Viewer), 3);
        assert_eq!(count_for(Operator), 16);
        assert_eq!(count_for(Admin), 6);
    }

    #[test]
    fn the_role_gate_is_a_real_hierarchy() {
        assert!(Admin.allows(Admin) && Admin.allows(Operator) && Admin.allows(Viewer));
        assert!(Operator.allows(Operator) && Operator.allows(Viewer) && !Operator.allows(Admin));
        assert!(Viewer.allows(Viewer) && !Viewer.allows(Operator) && !Viewer.allows(Admin));
    }

    #[test]
    fn a_concrete_path_matches_its_template_and_extracts_the_id() {
        let (def, params) = match_route("POST", "/identities/abc-123/split").expect("matches");
        assert_eq!(def.upstream, "/v1/identities/:id/split");
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].0, "id");
        assert_eq!(params[0].1, "abc-123");
        let up = build_upstream(def, &params).expect("builds");
        assert_eq!(up, "/v1/identities/abc-123/split");
    }

    #[test]
    fn a_two_parameter_path_keeps_both_names_intact() {
        let (def, params) =
            match_route("POST", "/identities/aaa/identifiers/bbb/unlink").expect("matches");
        assert_eq!(
            def.path,
            "/identities/:id/identifiers/:identifier_id/unlink"
        );
        let up = build_upstream(def, &params).expect("builds");
        assert_eq!(up, "/v1/identities/aaa/identifiers/bbb/unlink");
    }

    #[test]
    fn a_path_segment_cannot_escape_the_upstream_path() {
        let (def, _) = match_route("POST", "/identities/x/split").expect("matches");
        let bad = vec![("id", "../admin".to_string())];
        assert!(build_upstream(def, &bad).is_err());
    }

    #[test]
    fn a_body_that_names_a_tenant_is_refused() {
        assert!(reject_tenant_in_body(&json!({"tenant_id": "x"})).is_err());
        assert!(reject_tenant_in_body(&json!({"account_id": "x"})).is_err());
        assert!(reject_tenant_in_body(
            &json!({"subject": {"identifier": {"kind":"email","value":"a@b.c"}}})
        )
        .is_ok());
    }

    #[test]
    fn a_suppression_lift_needs_admin_and_an_opt_out_does_not() {
        let def = ROUTES
            .iter()
            .find(|d| d.path == "/events/suppression")
            .expect("row");
        assert!(lift_requires_admin(
            def,
            Some(&json!({"event": {"action": "unsuppressed"}}))
        ));
        assert!(!lift_requires_admin(
            def,
            Some(&json!({"event": {"action": "revoked"}}))
        ));
        let other = ROUTES.iter().find(|d| d.path == "/checks").expect("row");
        assert!(!lift_requires_admin(
            other,
            Some(&json!({"event": {"action": "unsuppressed"}}))
        ));
    }

    #[test]
    fn get_routes_never_share_a_path_with_a_post_route_of_a_different_role() {
        for d in ROUTES {
            for o in ROUTES {
                if d.path == o.path && d.method != o.method {
                    assert_eq!(d.min, o.min, "{} must hold one role gate", d.path);
                }
            }
        }
    }
}

// ── THE ACCOUNT'S OWN CONSENT-LAYER CONNECTION (kanban t_1cddfe59, C2) ─────────────────────────
//
// One credential per product per account. An account owner connects their account from the
// Consents screen with the account's consent-layer ADMIN credential (issued at the consent
// service, subject coreswift:<account>:admin). CoreSwift:
//   1. asks the service who that credential is (`whoami`) and refuses anything that is not an
//      admin credential for a tenant;
//   2. mints the account's WORKING credential at the service (`POST /v1/admin/credentials`,
//      subject coreswift:<account>:operator, role operator);
//   3. seals BOTH tokens with `secret_box` and stores them in `consent_layer_credentials`
//      (status active, rotated_at now) — neither token is ever returned to the browser, logged,
//      or echoed in an error.
// A rotation mints a new working credential and revokes the replaced one at the service; a
// disconnect revokes the working credential, sets status revoked and clears the sealed values, so
// every consent call for the account fails closed until it is connected again.
//
// The token hash and every field encryption stay in the service: CoreSwift stores only the bearer
// credential (sealed at rest). No call here sends a message.

/// What an account owner (or an agent speaking for the account) can do about its connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionOp {
    /// Read the connection state. Any signed-in member may read it; it carries no token.
    Status,
    /// Connect: body `{admin_credential, label?}` — pasted account admin credential.
    Set,
    /// Rotate the working credential at the service, keeping the connected admin credential.
    Rotate,
    /// Disconnect: revoke the working credential, status revoked, sealed values cleared.
    Disconnect,
}

fn need_account_admin(actor: &Actor, what: &str) -> Result<(), CallError> {
    if actor.role.allows(Admin) {
        Ok(())
    } else {
        Err(CallError::Forbidden(format!(
            "Changing the consent-layer connection needs an account administrator ({what})."
        )))
    }
}

/// The wire shape of a connection: NEVER a token. `connected` means the account has its own active
/// sealed credential pair; `server_canary` means this account is the one the server's env canary
/// credential names (the last-resort fallback for a single account only).
async fn connection_json(
    state: &AppState,
    tenant_id: Uuid,
    st: Option<&crate::consent_layer::CredentialState>,
) -> Value {
    let active = st
        .map(|s| s.status.eq_ignore_ascii_case("active"))
        .unwrap_or(false);
    let has_any = st.map(|s| s.has_operator || s.has_admin).unwrap_or(false);
    let connected = active && has_any;
    let env_canary = crate::consent_layer::env_canary_for(tenant_id);
    let _ = state;
    json!({
        "connected": connected,
        "ready": connected || env_canary,
        "status": st.map(|s| s.status.clone()).unwrap_or_else(|| "none".to_string()),
        "label": st.and_then(|s| s.label.clone()),
        "created_at": st.and_then(|s| s.created_at.as_ref()).map(|t| t.to_rfc3339()),
        "rotated_at": st.and_then(|s| s.rotated_at.as_ref()).map(|t| t.to_rfc3339()),
        "updated_at": st.and_then(|s| s.updated_at.as_ref()).map(|t| t.to_rfc3339()),
        "service_tenant_id": st.and_then(|s| s.service_tenant_id),
        "has_operator_credential": st.map(|s| s.has_operator).unwrap_or(false),
        "has_admin_credential": st.map(|s| s.has_admin).unwrap_or(false),
        "has_capture_credential": st.map(|s| s.has_capture).unwrap_or(false),
        "server_canary": env_canary,
        "service_configured": crate::consent_layer::base_url().is_some(),
    })
}

/// Refusal of a pasted credential is the caller's to fix (a 400 with a sentence); a service that
/// cannot be reached is a fail-closed 503.
fn pasted_refusal(e: String) -> CallError {
    if e == "refused" {
        CallError::BadRequest(
            "The consent layer did not accept that admin credential — paste the account's consent-layer admin credential (it starts with cl_)."
                .into(),
        )
    } else {
        CallError::Unavailable(format!(
            "The consent layer could not be reached, so the credential was not stored: {e}"
        ))
    }
}

fn service_failure(e: String) -> CallError {
    if e == "refused" {
        CallError::Unavailable(
            "The consent layer refused the stored admin credential, so nothing was changed. Connect the account again with a fresh admin credential."
                .into(),
        )
    } else {
        CallError::Unavailable(format!(
            "The consent layer could not be reached, so nothing was changed: {e}"
        ))
    }
}

/// Run one connection operation for a resolved actor — the ONE place the HTTP routes, the console
/// and the MCP tools all meet.
pub async fn run_connection(
    state: &AppState,
    actor: &Actor,
    op: ConnectionOp,
    body: Option<Value>,
) -> Result<(u16, Value), CallError> {
    match op {
        ConnectionOp::Status => {
            let st = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            Ok((
                200,
                connection_json(state, actor.tenant_id, st.as_ref()).await,
            ))
        }
        ConnectionOp::Set => {
            need_account_admin(actor, "connect")?;
            let body = body.ok_or_else(|| {
                CallError::BadRequest(
                    "Send the account's consent-layer admin credential to connect it.".into(),
                )
            })?;
            let obj = body.as_object().ok_or_else(|| {
                CallError::BadRequest("The request body must be a JSON object.".into())
            })?;
            for k in obj.keys() {
                if k != "admin_credential" && k != "label" {
                    return Err(CallError::BadRequest(format!(
                        "`{k}` is not a field of a consent-layer connection request — send only `admin_credential` and an optional `label`."
                    )));
                }
            }
            let admin_token = obj
                .get("admin_credential")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    CallError::BadRequest(
                        "Paste the account's consent-layer admin credential (it starts with cl_) to connect this account."
                            .into(),
                    )
                })?;
            if admin_token.len() > 512 {
                return Err(CallError::BadRequest(
                    "That does not look like a consent-layer credential (it is far too long)."
                        .into(),
                ));
            }
            let label = obj
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let base = crate::consent_layer::base_url().ok_or_else(|| {
                CallError::Unavailable(
                    "The consent service address is not set on this server, so the credential could not be stored."
                        .into(),
                )
            })?;
            let who = crate::consent_layer::whoami(&base, admin_token)
                .await
                .map_err(pasted_refusal)?;
            if who.role != "admin" {
                return Err(CallError::BadRequest(format!(
                    "That credential has the {} role. Connecting an account needs the account's admin credential from the consent layer.",
                    who.role
                )));
            }
            let subject = format!("coreswift:{}:operator", actor.tenant_id);
            let label_text = label.unwrap_or("CoreSwift consents");
            let minted = crate::consent_layer::mint_credential(
                &base,
                admin_token,
                &subject,
                "operator",
                None,
                label_text,
            )
            .await
            .map_err(service_failure)?;
            // The account's capture credential (kanban t_7832c786): the consent service accepts a
            // `form_submission` grant ONLY from a `system_integration` credential, so the public
            // newsletter page and lead form record through this one — never through the operator
            // credential the console uses.
            let capture = crate::consent_layer::mint_credential(
                &base,
                admin_token,
                &format!("coreswift:{}:capture", actor.tenant_id),
                "system_integration",
                Some("coreswift"),
                &format!("{label_text} (public forms)"),
            )
            .await
            .map_err(service_failure)?;
            let prev = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            crate::consent_layer::store_connection(
                &state.db,
                actor.tenant_id,
                admin_token,
                &minted.token,
                minted.id,
                &capture.token,
                capture.id,
                who.tenant_id,
                label,
            )
            .await
            .map_err(|e| {
                CallError::Unavailable(format!(
                    "The credential could not be stored, so this account is not connected: {e}"
                ))
            })?;
            // Retire the credentials this connection replaced, best effort (the local row is the
            // account's truth; a failed retire is logged for the daily reconciliation).
            for old in [
                prev.as_ref().and_then(|s| s.operator_credential_id),
                prev.as_ref().and_then(|s| s.capture_credential_id),
            ]
            .into_iter()
            .flatten()
            {
                let fresh = old == minted.id || old == capture.id;
                if !fresh {
                    if let Ok(false) =
                        crate::consent_layer::revoke_credential(&base, admin_token, old).await
                    {
                        tracing::warn!(
                            tenant = %actor.tenant_id,
                            "consent layer: the replaced credential could not be revoked at the service"
                        );
                    }
                }
            }
            let st = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            Ok((
                200,
                connection_json(state, actor.tenant_id, st.as_ref()).await,
            ))
        }
        ConnectionOp::Rotate => {
            need_account_admin(actor, "rotate")?;
            let base = crate::consent_layer::base_url().ok_or_else(|| {
                CallError::Unavailable(
                    "The consent service address is not set on this server, so nothing was rotated."
                        .into(),
                )
            })?;
            let admin_token = crate::consent_layer::open_admin_token(&state.db, actor.tenant_id)
                .await
                .ok_or_else(|| {
                    CallError::BadRequest(
                        "This account is not connected to the consent layer — connect it with its admin credential first."
                            .into(),
                    )
                })?;
            let prev = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            let subject = format!("coreswift:{}:operator", actor.tenant_id);
            let label_text = prev
                .as_ref()
                .and_then(|s| s.label.clone())
                .unwrap_or_else(|| "CoreSwift consents".to_string());
            let minted = crate::consent_layer::mint_credential(
                &base,
                &admin_token,
                &subject,
                "operator",
                None,
                &label_text,
            )
            .await
            .map_err(service_failure)?;
            crate::consent_layer::replace_operator_credential(
                &state.db,
                actor.tenant_id,
                &minted.token,
                minted.id,
            )
            .await
            .map_err(|e| {
                CallError::Unavailable(format!("The rotated credential could not be stored: {e}"))
            })?;
            // Rotate the capture credential too (kanban t_7832c786): a rotation replaces every
            // working credential the account holds, never leaving the old one alive.
            let capture = crate::consent_layer::mint_credential(
                &base,
                &admin_token,
                &format!("coreswift:{}:capture", actor.tenant_id),
                "system_integration",
                Some("coreswift"),
                &format!("{label_text} (public forms)"),
            )
            .await
            .map_err(service_failure)?;
            crate::consent_layer::replace_capture_credential(
                &state.db,
                actor.tenant_id,
                &capture.token,
                capture.id,
            )
            .await
            .map_err(|e| {
                CallError::Unavailable(format!(
                    "The rotated capture credential could not be stored: {e}"
                ))
            })?;
            for old in [
                prev.as_ref().and_then(|s| s.operator_credential_id),
                prev.as_ref().and_then(|s| s.capture_credential_id),
            ]
            .into_iter()
            .flatten()
            {
                let fresh = old == minted.id || old == capture.id;
                if !fresh {
                    if let Ok(false) =
                        crate::consent_layer::revoke_credential(&base, &admin_token, old).await
                    {
                        tracing::warn!(
                            tenant = %actor.tenant_id,
                            "consent layer: the replaced credential could not be revoked at the service"
                        );
                    }
                }
            }
            let st = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            Ok((
                200,
                connection_json(state, actor.tenant_id, st.as_ref()).await,
            ))
        }
        ConnectionOp::Disconnect => {
            need_account_admin(actor, "disconnect")?;
            let prev = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            let Some(prev) = prev else {
                return Err(CallError::BadRequest(
                    "This account is not connected to the consent layer.".into(),
                ));
            };
            if !prev.status.eq_ignore_ascii_case("active") {
                let st = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
                return Ok((
                    200,
                    connection_json(state, actor.tenant_id, st.as_ref()).await,
                ));
            }
            // Retire the working credential at the service, best effort, BEFORE clearing it here.
            let mut service_revoked = false;
            if let (Some(base), Some(op_id)) = (
                crate::consent_layer::base_url(),
                prev.operator_credential_id,
            ) {
                if let Some(admin_token) =
                    crate::consent_layer::open_admin_token(&state.db, actor.tenant_id).await
                {
                    service_revoked =
                        crate::consent_layer::revoke_credential(&base, &admin_token, op_id)
                            .await
                            .unwrap_or(false);
                }
            }
            crate::consent_layer::mark_disconnected(&state.db, actor.tenant_id)
                .await
                .map_err(|e| {
                    CallError::Unavailable(format!(
                        "The credential could not be disconnected, so the account stays connected: {e}"
                    ))
                })?;
            let st = crate::consent_layer::credential_state(&state.db, actor.tenant_id).await;
            let mut out = connection_json(state, actor.tenant_id, st.as_ref()).await;
            out["service_revoked"] = json!(service_revoked);
            Ok((200, out))
        }
    }
}

/// What the caller asked for on the account's OWN consent-wording routes (kanban t_7832c786).
/// Not proxied to the service: the sentence an account shows on its own public forms is kept in
/// `consent_wording`, one row per purpose, and is what a granted event records as the wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordingOp {
    /// `GET /api/consent/wording` — both sentences with their versions.
    Get,
    /// `PUT /api/consent/wording` — save one sentence; a changed word is a NEW version.
    Set,
    /// `GET /api/consent/captures` — the newest evidence rows and where each stands.
    Captures,
}

/// The account's own consent wording and its capture evidence. Same actor as every other consent
/// route (session or issued key); the account comes from that credential, never from the body.
pub async fn run_wording(
    state: &AppState,
    actor: &Actor,
    op: WordingOp,
    body: Option<Value>,
) -> Result<(u16, Value), CallError> {
    match op {
        WordingOp::Get => {
            let items = crate::consent_capture::wording_all(&state.db, actor.tenant_id)
                .await
                .map_err(|e| {
                    CallError::Unavailable(format!("The consent wording could not be read: {e}"))
                })?;
            Ok((
                200,
                json!({
                    "purposes": items.iter().map(|w| w.to_json()).collect::<Vec<_>>(),
                }),
            ))
        }
        WordingOp::Captures => {
            let rows = crate::consent_capture::recent_for_tenant(&state.db, actor.tenant_id, 20)
                .await
                .map_err(|e| {
                    CallError::Unavailable(format!(
                        "The recent consent captures could not be read: {e}"
                    ))
                })?;
            Ok((200, json!({ "captures": rows })))
        }
        WordingOp::Set => {
            if !actor.role.allows(ConsentRole::Admin) {
                return Err(CallError::Forbidden(
                    "Only an account administrator can change the consent sentence on the public \
                     forms."
                        .to_string(),
                ));
            }
            let body = body.unwrap_or(Value::Null);
            if let Some(obj) = body.as_object() {
                if ["tenant_id", "account_id", "workspace_id"]
                    .iter()
                    .any(|k| obj.contains_key(*k))
                {
                    return Err(CallError::BadRequest(
                        "The account comes from your sign-in or API key, never from the body."
                            .to_string(),
                    ));
                }
            }
            let purpose = body
                .get("purpose")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let text = body.get("text").and_then(Value::as_str).unwrap_or("");
            let writer: Option<Uuid> = match Uuid::parse_str(actor.subject.trim()) {
                Ok(id) => sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            };
            let (wording, changed) = crate::consent_capture::set_wording(
                &state.db,
                actor.tenant_id,
                &purpose,
                text,
                writer,
            )
            .await
            .map_err(CallError::BadRequest)?;
            Ok((
                200,
                json!({
                    "wording": wording.to_json(),
                    "changed": changed,
                }),
            ))
        }
    }
}

/// The ONE handler behind `GET|PUT|DELETE /api/consent/connection` and
/// `POST /api/consent/connection/rotate`. Same session-or-issued-key actor as the 25 consent
/// routes; the account comes from that credential, never from the body.
async fn connection_http(State(state): State<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    let claims = req
        .extensions()
        .get::<crate::auth::models::Claims>()
        .cloned();
    let op = match (method.as_str(), path.ends_with("/rotate")) {
        ("GET", false) => ConnectionOp::Status,
        ("PUT", false) => ConnectionOp::Set,
        ("DELETE", false) => ConnectionOp::Disconnect,
        ("POST", true) => ConnectionOp::Rotate,
        _ => {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                Json(json!({
                    "error": true,
                    "code": "method_not_allowed",
                    "message": "That method is not offered on this consent-layer connection route.",
                    "retryable": false
                })),
            )
                .into_response();
        }
    };
    let bytes = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return error_response(CallError::BadRequest(
                "the request body could not be read".into(),
            ));
        }
    };
    let body: Option<Value> = if bytes.is_empty() {
        None
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Some(v),
            Err(_) => {
                return error_response(CallError::BadRequest(
                    "the request body is not valid JSON".into(),
                ));
            }
        }
    };
    let Some(actor) = actor(&state, &headers, claims.as_ref()).await else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "error": true,
                "code": "unauthorized",
                "message": "Sign in or present an API key.",
                "retryable": false
            })),
        )
            .into_response();
    };
    match run_connection(&state, &actor, op, body).await {
        Ok((status, json)) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            (code, [(header::CACHE_CONTROL, "no-store")], Json(json)).into_response()
        }
        Err(e) => error_response(e),
    }
}

/// The ONE handler behind `GET|PUT /api/consent/wording` and `GET /api/consent/captures`.
/// Same session-or-issued-key actor as the 25 consent routes; the account comes from that
/// credential, never from the body.
async fn wording_http(State(state): State<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    let claims = req
        .extensions()
        .get::<crate::auth::models::Claims>()
        .cloned();
    let op = match (method.as_str(), path.ends_with("/captures")) {
        ("GET", false) => WordingOp::Get,
        ("PUT", false) => WordingOp::Set,
        ("GET", true) => WordingOp::Captures,
        _ => {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                Json(json!({
                    "error": true,
                    "code": "method_not_allowed",
                    "message": "That method is not offered on this consent-wording route.",
                    "retryable": false
                })),
            )
                .into_response();
        }
    };
    let bytes = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return error_response(CallError::BadRequest(
                "the request body could not be read".into(),
            ));
        }
    };
    let body: Option<Value> = if bytes.is_empty() {
        None
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Some(v),
            Err(_) => {
                return error_response(CallError::BadRequest(
                    "the request body is not valid JSON".into(),
                ));
            }
        }
    };
    let Some(actor) = actor(&state, &headers, claims.as_ref()).await else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "error": true,
                "code": "unauthorized",
                "message": "Sign in or present an API key.",
                "retryable": false
            })),
        )
            .into_response();
    };
    match run_wording(&state, &actor, op, body).await {
        Ok((status, json)) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            (code, [(header::CACHE_CONTROL, "no-store")], Json(json)).into_response()
        }
        Err(e) => error_response(e),
    }
}

/// `POST /api/internal/consent-credential` — the operator/provisioning door that stores an
/// account's two sealed consent credentials (`x-internal-key`). Used by the fleet's provisioning
/// script after the consent service mints the pair (CLI `mint-credential`); not reachable by any
/// workspace session or issued key. Refuses a tenant the database does not know, seals with
/// `secret_box` (fail closed when CORESWIFT_SECRET is unset), and never echoes a token.
pub async fn store_credential(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = state.config.internal_sync_key.clone();
    if expected.is_empty() || key != expected {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": true, "code": "unauthorized", "message": "not authorised" })),
        )
            .into_response();
    }
    let Some(tenant_id) = body
        .get("tenant_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return error_response(CallError::BadRequest(
            "tenant_id (a uuid) is required".into(),
        ));
    };
    let exists: Option<Uuid> = crate::tenant_context::service(async {
        sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
    })
    .await;
    if exists.is_none() {
        return error_response(CallError::BadRequest(
            "that account does not exist here".into(),
        ));
    }
    // Server-side retire (kanban t_1cddfe59): `{"tenant_id": ..., "disconnect": true}` marks the
    // account disconnected (status revoked, both sealed values cleared). Same effect as the
    // owner's Disconnect button, for a provisioning script that has no session.
    if body.get("disconnect").and_then(Value::as_bool) == Some(true) {
        return match crate::consent_layer::mark_disconnected(&state.db, tenant_id).await {
            Ok(()) => (
                StatusCode::OK,
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "disconnected": true, "tenant_id": tenant_id })),
            )
                .into_response(),
            Err(why) => error_response(CallError::BadRequest(why)),
        };
    }
    let op_raw = body
        .get("operator_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let admin_raw = body
        .get("admin_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if op_raw.is_none() && admin_raw.is_none() {
        return error_response(CallError::BadRequest(
            "give operator_token and/or admin_token".into(),
        ));
    }
    let mut seal_err = false;
    let op_sealed = match op_raw.map(|t| crate::secret_box::seal(tenant_id, t)) {
        Some(Ok(v)) => Some(v),
        Some(Err(_)) => {
            seal_err = true;
            None
        }
        None => None,
    };
    let admin_sealed = match admin_raw.map(|t| crate::secret_box::seal(tenant_id, t)) {
        Some(Ok(v)) => Some(v),
        Some(Err(_)) => {
            seal_err = true;
            None
        }
        None => None,
    };
    if seal_err {
        return error_response(CallError::Unavailable(
            "the server's encryption key is not configured, so the credential was not stored"
                .into(),
        ));
    }
    let label = body.get("label").and_then(Value::as_str);
    let op_cred_id = body
        .get("operator_credential_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let admin_cred_id = body
        .get("admin_credential_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let service_tenant_id = body
        .get("service_tenant_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let saved = crate::tenant_context::service(async {
        sqlx::query(
            "INSERT INTO consent_layer_credentials
                 (tenant_id, operator_bearer_sealed, admin_bearer_sealed, label,
                  status, rotated_at, operator_credential_id, admin_credential_id, service_tenant_id)
             VALUES ($1, $2, $3, $4, 'active', now(), $5, $6, $7)
             ON CONFLICT (tenant_id) DO UPDATE SET
                 operator_bearer_sealed = COALESCE(EXCLUDED.operator_bearer_sealed, consent_layer_credentials.operator_bearer_sealed),
                 admin_bearer_sealed    = COALESCE(EXCLUDED.admin_bearer_sealed, consent_layer_credentials.admin_bearer_sealed),
                 label                  = COALESCE(EXCLUDED.label, consent_layer_credentials.label),
                 status                 = 'active',
                 rotated_at             = now(),
                 operator_credential_id = COALESCE(EXCLUDED.operator_credential_id, consent_layer_credentials.operator_credential_id),
                 admin_credential_id    = COALESCE(EXCLUDED.admin_credential_id, consent_layer_credentials.admin_credential_id),
                 service_tenant_id      = COALESCE(EXCLUDED.service_tenant_id, consent_layer_credentials.service_tenant_id),
                 updated_at             = now()",
        )
        .bind(tenant_id)
        .bind(op_sealed)
        .bind(admin_sealed)
        .bind(label)
        .bind(op_cred_id)
        .bind(admin_cred_id)
        .bind(service_tenant_id)
        .execute(&state.db)
        .await
    })
    .await;
    match saved {
        Ok(_) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "stored": true, "tenant_id": tenant_id })),
        )
            .into_response(),
        Err(_) => error_response(CallError::Unavailable(
            "the credential could not be stored".into(),
        )),
    }
}
