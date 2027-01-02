//! The consent, suppression and identity layer as NAMED MCP tools (`t_fae4f6a9` — the MCP door
//! of the four-door bar for the CoreSwift arm).
//!
//! Every one of the consent service's 25 operations is a tool on CoreSwift's own MCP door
//! (`POST /api/mcp`), named `coreswift_consent_*`, with the SAME tenant, role gate and approval
//! gate as the REST route it mirrors. The tool calls [`crate::consent_api::run`] — the exact
//! function the `/api/consent/**` handler calls — with the caller's REAL MCP role mapped to the
//! consent vocabulary (ReadOnly → viewer, Workspace → operator, Admin → admin). So:
//!
//! * MCP never broadens a permission: a Workspace key calling a merge, split, export, legal-hold
//!   or erasure-approval tool is refused by the door (the tool is not even listed), and a manual
//!   suppression LIFT (`record_suppression` with `action: "unsuppressed"`) is refused inside the
//!   one gate before any request reaches the service.
//! * MCP cannot approve its own sensitive action: erasure approval is its own tool and the
//!   service enforces the two-person rule (approver ≠ requester) behind it.
//! * A denied or suppressed contact check stays a denial — the check tools only return the
//!   service's decision; there is no send anywhere on this door.
//! * The tenant comes from the credential (`ctx.scope`); no tool takes a tenant argument, and a
//!   body naming one is refused by the same check the REST door runs.
//!
//! Door note (named per the amendment): CoreSwift's MCP door maps the `Admin` role to the
//! platform operator credential — an account owner's console session and a workspace key act as
//! `Workspace`. The six administrator-only tools therefore need an operator credential on MCP;
//! an account administrator uses the Consents screen in the console or the same `/api/consent`
//! route with their session. The gate is the same or stricter, never looser.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::consent_api::{self, Actor, CallError, ConsentRole};
use crate::AppState;

/// One named tool: the tool's suffix, the route row it mirrors, and what it is for.
pub struct Meta {
    suffix: &'static str,
    path: &'static str,
    method: &'static str,
    title: &'static str,
    detail: &'static str,
}

/// The 25 tools, one per consent operation. `path` must exist in [`consent_api::ROUTES`] — a
/// test pins that, so a route without a tool (or a tool without a route) fails the build.
pub const TOOLS: &[Meta] = &[
    Meta {
        suffix: "resolve_identity",
        path: "/identities/resolve",
        method: "POST",
        title: "Resolve an identity",
        detail: "INPUT: subject {identifier:{kind:'email'|'phone',value}} and/or a known identifier/identity id. OUTPUT: the identity (masked addresses, match confidence) or a fresh record. WRITES: creates the identity/identifier mapping in this account's consent tenant when absent. Role: operator.",
    },
    Meta {
        suffix: "search_identities",
        path: "/identities/search",
        method: "POST",
        title: "Search identities",
        detail: "INPUT: query text, or an email/phone; optional limit. OUTPUT: matching identities with masked addresses and status. READ ONLY — writes nothing. Role: viewer.",
    },
    Meta {
        suffix: "link_identifier",
        path: "/identities/:id/identifiers",
        method: "POST",
        title: "Link an identifier to an identity",
        detail: "INPUT: identity_id + identifier {kind, value} (+ optional evidence). OUTPUT: the linked identifier. WRITES: adds the address/number to the identity so one person has one record. Role: operator.",
    },
    Meta {
        suffix: "unlink_identifier",
        path: "/identities/:id/identifiers/:identifier_id/unlink",
        method: "POST",
        title: "Unlink an identifier",
        detail: "INPUT: identity_id + identifier_id. OUTPUT: the unlink result. WRITES: detaches the address/number from the identity (correction). Role: operator.",
    },
    Meta {
        suffix: "record_consent",
        path: "/events/consent",
        method: "POST",
        title: "Record a consent event",
        detail: "INPUT: subject, event {action:'granted'|'revoked', channel, purpose, wording, evidence, captured_at, source, actor, idempotency_key}. OUTPUT: the stored event id. WRITES: appends proof of permission or opt-in. Role: operator.",
    },
    Meta {
        suffix: "record_suppression",
        path: "/events/suppression",
        method: "POST",
        title: "Record a suppression event",
        detail: "INPUT: subject, event {action:'revoked'|'suppressed'|'unsuppressed', channel, reason, purpose?, source, actor, captured_at, idempotency_key}. OUTPUT: the stored event. WRITES: records an opt-out/block; action 'unsuppressed' LIFTS a suppression and needs the admin role (refused for an operator). Role: operator (lift: admin).",
    },
    Meta {
        suffix: "record_engagement",
        path: "/events/engagement",
        method: "POST",
        title: "Record an engagement event",
        detail: "INPUT: subject, event (a reply, booking, purchase — the warm-making engagement) with source and captured_at. OUTPUT: the stored event. WRITES: records engagement evidence. Role: operator.",
    },
    Meta {
        suffix: "check_contact",
        path: "/checks",
        method: "POST",
        title: "Check one contact",
        detail: "INPUT: subject {identifier {kind,value}} or identity_id, channel ('email'|'sms'), purpose ('marketing'|'service'|'transactional'), optional campaign_ref/correlation_key. OUTPUT: allowed, code, reason, must_block, decision_id, valid_until. READ ONLY (logs a decision). A denial is final — never a send. Role: operator.",
    },
    Meta {
        suffix: "check_contacts_batch",
        path: "/checks/batch",
        method: "POST",
        title: "Check a batch of contacts",
        detail: "INPUT: items[] (up to 500) each a contact-check request. OUTPUT: one decision per item. READ ONLY (logs decisions). Role: operator.",
    },
    Meta {
        suffix: "get_decision",
        path: "/checks/:id",
        method: "GET",
        title: "Look up a decision",
        detail: "INPUT: decision_id. OUTPUT: the stored decision with its code and reason. READ ONLY. Role: viewer.",
    },
    Meta {
        suffix: "get_permission_summary",
        path: "/identities/:id/permissions",
        method: "GET",
        title: "Permission summary for one person",
        detail: "INPUT: identity_id. OUTPUT: the identifier × channel × purpose permission grid with suppressions. READ ONLY. Role: viewer.",
    },
    Meta {
        suffix: "get_timeline",
        path: "/identities/:id/events",
        method: "GET",
        title: "Identity timeline",
        detail: "INPUT: identity_id. OUTPUT: the ordered consent, suppression and engagement events for the person. READ ONLY. Role: viewer.",
    },
    Meta {
        suffix: "warm_eligibility",
        path: "/identities/:id/warm-eligibility",
        method: "GET",
        title: "Warm eligibility",
        detail: "INPUT: identity_id. OUTPUT: whether CoreSwift may hold this contact (warm-only caller) and why. READ ONLY. Role: operator.",
    },
    Meta {
        suffix: "request_merge_review",
        path: "/match-reviews",
        method: "POST",
        title: "Request a merge review",
        detail: "INPUT: the two identity ids that look like one person (+ evidence). OUTPUT: the review row id. WRITES: queues a review — does NOT merge. Role: operator.",
    },
    Meta {
        suffix: "list_match_reviews",
        path: "/match-reviews",
        method: "GET",
        title: "List merge reviews",
        detail: "INPUT: none. OUTPUT: the open match-review queue. READ ONLY. Role: operator.",
    },
    Meta {
        suffix: "dismiss_match_review",
        path: "/match-reviews/:id/dismiss",
        method: "POST",
        title: "Dismiss a merge review",
        detail: "INPUT: match_review_id (+ optional reason). OUTPUT: the review marked dismissed. WRITES: closes a review without merging. Role: operator.",
    },
    Meta {
        suffix: "merge_identities",
        path: "/identities/merge",
        method: "POST",
        title: "Merge two identities",
        detail: "INPUT: the identity to keep and the identity to fold in (+ reason). OUTPUT: the surviving identity. WRITES: destructive merge — needs the admin role.",
    },
    Meta {
        suffix: "split_identity",
        path: "/identities/:id/split",
        method: "POST",
        title: "Split an identity",
        detail: "INPUT: identity_id and which identifiers move to a new record. OUTPUT: the new identity. WRITES: destructive split — needs the admin role.",
    },
    Meta {
        suffix: "import_records",
        path: "/imports",
        method: "POST",
        title: "Import permission records",
        detail: "INPUT: records[] and mode 'dry_run'|'commit' (+ idempotency_key). OUTPUT: the import report id and counts. WRITES: commit imports permissions; dry_run writes nothing. Role: operator.",
    },
    Meta {
        suffix: "get_import_report",
        path: "/imports/:id",
        method: "GET",
        title: "Read an import report",
        detail: "INPUT: import_id. OUTPUT: the import's per-record result counts. READ ONLY. Role: operator.",
    },
    Meta {
        suffix: "export_identity",
        path: "/identities/:id/export",
        method: "POST",
        title: "Export one identity record",
        detail: "INPUT: identity_id (+ purpose). OUTPUT: the person's full record. WRITES an audit entry. Admin role only.",
    },
    Meta {
        suffix: "set_legal_hold",
        path: "/identities/:id/legal-holds",
        method: "POST",
        title: "Place a legal hold",
        detail: "INPUT: identity_id (+ matter/reason). OUTPUT: the hold record. WRITES: freezes erasure on the record. Admin role only.",
    },
    Meta {
        suffix: "release_legal_hold",
        path: "/legal-holds/:id/release",
        method: "POST",
        title: "Release a legal hold",
        detail: "INPUT: legal_hold_id. OUTPUT: the released hold. WRITES: lifts the freeze. Admin role only.",
    },
    Meta {
        suffix: "request_erasure",
        path: "/identities/:id/erasure-requests",
        method: "POST",
        title: "Request erasure",
        detail: "INPUT: identity_id (+ reason). OUTPUT: the pending erasure request. WRITES: creates the request; it is NOT erased until a second person approves. Role: operator.",
    },
    Meta {
        suffix: "approve_erasure",
        path: "/erasure-requests/:id/approve",
        method: "POST",
        title: "Approve an erasure request",
        detail: "INPUT: erasure_request_id. OUTPUT: the erasure result. WRITES: erases/anonymises the record. Admin role only, and the service refuses the requester (two-person rule).",
    },
];

/// The four ACCOUNT-CONNECTION tools (kanban t_1cddfe59, C2): the account's own consent-layer
/// credential state, not one of the service's 25 consent operations. They call
/// [`crate::consent_api::run_connection`] — the exact function the `/api/consent/connection`
/// routes call — with the same actor mapping (ReadOnly → viewer, Workspace → operator,
/// Admin → admin). Reading the state (no token) is open to every role; connecting, rotating and
/// disconnecting need the door's Admin role, and the account always comes from the credential
/// (`ctx.scope`), never from an argument. No token is ever returned.
pub struct ConnectionMeta {
    suffix: &'static str,
    op: crate::consent_api::ConnectionOp,
    min: ConsentRole,
    title: &'static str,
    detail: &'static str,
    params: &'static [&'static str],
}

pub const CONNECTION_TOOLS: &[ConnectionMeta] = &[
    ConnectionMeta {
        suffix: "connection_status",
        op: crate::consent_api::ConnectionOp::Status,
        min: ConsentRole::Viewer,
        title: "Consent-layer connection state",
        detail: "INPUT: none. OUTPUT: whether this account has its own consent-layer credential (connected), its status, label and when it was connected/rotated — never a token. READ ONLY. Role: any (viewer and up).",
        params: &[],
    },
    ConnectionMeta {
        suffix: "connection_set",
        op: crate::consent_api::ConnectionOp::Set,
        min: ConsentRole::Admin,
        title: "Connect this account to the consent layer",
        detail: "INPUT: admin_credential (the account's consent-layer admin credential, starts with cl_) and an optional label. OUTPUT: the connection state. WRITES: seals the admin credential and the account's own working credential at the service; no token is returned. Role: account administrator (admin).",
        params: &["admin_credential", "label"],
    },
    ConnectionMeta {
        suffix: "connection_rotate",
        op: crate::consent_api::ConnectionOp::Rotate,
        min: ConsentRole::Admin,
        title: "Rotate this account's consent-layer credential",
        detail: "INPUT: none. OUTPUT: the connection state. WRITES: replaces the working credential at the consent layer and retires the old one; the admin credential stays. Role: account administrator (admin).",
        params: &[],
    },
    ConnectionMeta {
        suffix: "connection_disconnect",
        op: crate::consent_api::ConnectionOp::Disconnect,
        min: ConsentRole::Admin,
        title: "Disconnect this account from the consent layer",
        detail: "INPUT: none. OUTPUT: the connection state. WRITES: retires the working credential at the service and clears the stored ones — every consent call fails closed until it is connected again. Role: account administrator (admin).",
        params: &[],
    },
];

/// How many connection tools are on the door (tests, caps census).
pub fn connection_tool_names() -> Vec<String> {
    CONNECTION_TOOLS
        .iter()
        .map(|m| format!("coreswift_consent_{}", m.suffix))
        .collect()
}

fn connection_tool_spec(meta: &ConnectionMeta) -> ToolSpec {
    let mut props = serde_json::Map::new();
    for p in meta.params {
        match *p {
            "admin_credential" => {
                props.insert(
                    "admin_credential".into(),
                    json!({"type": "string", "description": "The account's consent-layer ADMIN credential (starts with cl_). It is sealed at once and never returned."}),
                );
            }
            "label" => {
                props.insert(
                    "label".into(),
                    json!({"type": "string", "description": "Optional short label for this connection, shown on the Consents screen."}),
                );
            }
            _ => {}
        }
    }
    let schema = json!({
        "type": "object",
        "properties": Value::Object(props),
        "additionalProperties": false
    });
    let name = format!("coreswift_consent_{}", meta.suffix);
    let description = format!("{}. {}", meta.title, meta.detail);
    let spec = if meta.min == ConsentRole::Viewer {
        ToolSpec::read(&name, &description)
    } else {
        ToolSpec::write(&name, &description)
    };
    spec.schema(schema).min_role(role_to_door(meta.min))
}

async fn call_connection(
    state: &AppState,
    meta: &ConnectionMeta,
    ctx: &Ctx,
    args: Value,
) -> Result<Value, ToolError> {
    let tenant_id = ctx
        .scope
        .ids()
        .first()
        .copied()
        .ok_or(ToolError::NotFound)?;
    let role = role_from_door(ctx.caller.role);
    let actor = Actor {
        tenant_id,
        role,
        subject: ctx.caller.subject.clone(),
    };
    let body = match args {
        Value::Null => None,
        Value::Object(m) if m.is_empty() => None,
        Value::Object(m) => Some(Value::Object(m)),
        _ => return Err(ToolError::Invalid("arguments must be a JSON object".into())),
    };
    match consent_api::run_connection(state, &actor, meta.op, body).await {
        Ok((status, payload)) => Ok(json!({ "status": status, "body": payload })),
        Err(CallError::Forbidden(m)) => Err(ToolError::Forbidden(m)),
        Err(CallError::BadRequest(m)) => Err(ToolError::Invalid(m)),
        Err(CallError::NotEnabled) => Err(ToolError::Unavailable(
            "The consent layer is not switched on for this account yet.".into(),
        )),
        Err(CallError::Unavailable(why)) => Err(ToolError::Unavailable(why)),
    }
}

/// The account's OWN consent wording and capture evidence as named tools (kanban t_7832c786). Each
/// calls [`crate::consent_api::run_wording`] — the exact function the `/api/consent/wording` and
/// `/api/consent/captures` routes call — with the same role gate. The account always comes from
/// the credential (`ctx.scope`), never from an argument.
pub struct WordingMeta {
    suffix: &'static str,
    op: crate::consent_api::WordingOp,
    min: ConsentRole,
    title: &'static str,
    detail: &'static str,
    params: &'static [&'static str],
}

pub const WORDING_TOOLS: &[WordingMeta] = &[
    WordingMeta {
        suffix: "wording_get",
        op: crate::consent_api::WordingOp::Get,
        min: ConsentRole::Viewer,
        title: "Consent wording on the public forms",
        detail: "INPUT: none. OUTPUT: the two consent sentences this account shows on its public newsletter page and its lead form, each with the version string the consent service records. READ ONLY — writes nothing. Role: any (viewer and up).",
        params: &[],
    },
    WordingMeta {
        suffix: "wording_set",
        op: crate::consent_api::WordingOp::Set,
        min: ConsentRole::Admin,
        title: "Change the consent sentence on a public form",
        detail: "INPUT: purpose ('newsletter' or 'marketing') and text (the exact sentence a person agrees to). OUTPUT: the saved sentence, its version and whether the words changed. WRITES: replaces the sentence both public forms show; a changed word is a NEW version and the old version stays on the captures it produced. Role: account administrator (admin).",
        params: &["purpose", "text"],
    },
    WordingMeta {
        suffix: "captures_list",
        op: crate::consent_api::WordingOp::Captures,
        min: ConsentRole::Viewer,
        title: "Recent consent captures from the public forms",
        detail: "INPUT: none. OUTPUT: the newest 20 answers from the public forms — purpose, granted/denied, the wording version and text, the evidence reference (submission id), and whether the grant reached the consent service (sent, queued or refused). READ ONLY. Role: any (viewer and up).",
        params: &[],
    },
];

/// The tool names of the wording tools (tests, census).
pub fn wording_tool_names() -> Vec<String> {
    WORDING_TOOLS
        .iter()
        .map(|m| format!("coreswift_consent_{}", m.suffix))
        .collect()
}

fn wording_tool_spec(meta: &WordingMeta) -> ToolSpec {
    let mut props = serde_json::Map::new();
    for p in meta.params {
        match *p {
            "purpose" => {
                props.insert(
                    "purpose".into(),
                    json!({"type": "string", "enum": ["newsletter", "marketing"], "description": "Which box the sentence is for: the newsletter subscribe page + newsletter box, or the marketing box."}),
                );
            }
            "text" => {
                props.insert(
                    "text".into(),
                    json!({"type": "string", "description": "The exact sentence a person agrees to, shown beside the box. Changing the words makes a new version."}),
                );
            }
            _ => {}
        }
    }
    let schema = json!({
        "type": "object",
        "properties": Value::Object(props),
        "additionalProperties": false
    });
    let name = format!("coreswift_consent_{}", meta.suffix);
    let description = format!("{}. {}", meta.title, meta.detail);
    let spec = if meta.min == ConsentRole::Viewer {
        ToolSpec::read(&name, &description)
    } else {
        ToolSpec::write(&name, &description)
    };
    spec.schema(schema).min_role(role_to_door(meta.min))
}

async fn call_wording(
    state: &AppState,
    meta: &WordingMeta,
    ctx: &Ctx,
    args: Value,
) -> Result<Value, ToolError> {
    let tenant_id = ctx
        .scope
        .ids()
        .first()
        .copied()
        .ok_or(ToolError::NotFound)?;
    let role = role_from_door(ctx.caller.role);
    let actor = Actor {
        tenant_id,
        role,
        subject: ctx.caller.subject.clone(),
    };
    let body = match args {
        Value::Null => None,
        Value::Object(m) if m.is_empty() => None,
        Value::Object(m) => Some(Value::Object(m)),
        _ => return Err(ToolError::Invalid("arguments must be a JSON object".into())),
    };
    match consent_api::run_wording(state, &actor, meta.op, body).await {
        Ok((status, payload)) => Ok(json!({ "status": status, "body": payload })),
        Err(CallError::Forbidden(m)) => Err(ToolError::Forbidden(m)),
        Err(CallError::BadRequest(m)) => Err(ToolError::Invalid(m)),
        Err(CallError::NotEnabled) => Err(ToolError::Unavailable(
            "The consent layer is not switched on for this account yet.".into(),
        )),
        Err(CallError::Unavailable(why)) => Err(ToolError::Unavailable(why)),
    }
}

fn role_to_door(role: ConsentRole) -> Role {
    match role {
        ConsentRole::Viewer => Role::ReadOnly,
        ConsentRole::Operator => Role::Workspace,
        ConsentRole::Admin => Role::Admin,
    }
}

fn role_from_door(role: Role) -> ConsentRole {
    match role {
        Role::ReadOnly => ConsentRole::Viewer,
        Role::Workspace => ConsentRole::Operator,
        Role::Admin => ConsentRole::Admin,
    }
}

/// Which argument supplies a `:param`. `:id` picks the one id argument the operation takes;
/// `:identifier_id` is always `identifier_id`.
fn arg_for_param(param: &str, args: &serde_json::Map<String, Value>) -> Option<String> {
    let candidates: &[&str] = match param {
        "identifier_id" => &["identifier_id"],
        _ => &[
            "id",
            "identity_id",
            "decision_id",
            "import_id",
            "legal_hold_id",
            "erasure_request_id",
            "match_review_id",
        ],
    };
    candidates
        .iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str).map(|s| (k, s)))
        .map(|(_, s)| s.to_string())
}

fn tool_spec(meta: &Meta, min: ConsentRole, params: &[&str]) -> ToolSpec {
    let read_only = min == ConsentRole::Viewer
        || matches!(
            meta.suffix,
            "search_identities"
                | "get_decision"
                | "get_permission_summary"
                | "get_timeline"
                | "warm_eligibility"
                | "list_match_reviews"
                | "get_import_report"
        );
    let mut props = serde_json::Map::new();
    for p in params {
        match *p {
            "identifier_id" => {
                props.insert(
                    "identifier_id".into(),
                    json!({"type": "string", "description": "The identifier id from the permission summary or link result."}),
                );
            }
            _ => {
                props.insert(
                    "identity_id".into(),
                    json!({"type": "string", "description": "The identity id from a search/resolve result."}),
                );
            }
        }
    }
    let schema = json!({
        "type": "object",
        "properties": Value::Object(props),
        "additionalProperties": true
    });
    let name = format!("coreswift_consent_{}", meta.suffix);
    let description = format!("{}. {}", meta.title, meta.detail);
    let spec = if read_only {
        ToolSpec::read(&name, &description)
    } else {
        ToolSpec::write(&name, &description)
    };
    spec.schema(schema).min_role(role_to_door(min))
}

/// The minimum role for a tool's own listing — from the ONE route table.
pub fn min_role(meta: &Meta) -> Option<ConsentRole> {
    consent_api::role_for(meta.path, meta.method)
}

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let mut reg = reg;
    for meta in TOOLS {
        let min = min_role(meta).unwrap_or(ConsentRole::Admin);
        let spec = tool_spec(meta, min, params_of(meta.path));
        let st = state.clone();
        reg = reg.with_fn(spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { call(&st, meta, &ctx, args).await })
        });
    }
    for meta in CONNECTION_TOOLS {
        let spec = connection_tool_spec(meta);
        let st = state.clone();
        reg = reg.with_fn(spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { call_connection(&st, meta, &ctx, args).await })
        });
    }
    for meta in WORDING_TOOLS {
        let spec = wording_tool_spec(meta);
        let st = state.clone();
        reg = reg.with_fn(spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { call_wording(&st, meta, &ctx, args).await })
        });
    }
    reg
}

/// The template's `:param` names in order (or an empty slice).
fn params_of(template: &'static str) -> &'static [&'static str] {
    // Static lookup: the templates are a closed set in `consent_api::ROUTES`.
    match template {
        "/identities/:id/split"
        | "/identities/:id/identifiers"
        | "/identities/:id/permissions"
        | "/identities/:id/events"
        | "/identities/:id/warm-eligibility"
        | "/identities/:id/export"
        | "/identities/:id/legal-holds"
        | "/identities/:id/erasure-requests"
        | "/legal-holds/:id/release"
        | "/erasure-requests/:id/approve"
        | "/checks/:id"
        | "/match-reviews/:id/dismiss"
        | "/imports/:id" => &["id"],
        "/identities/:id/identifiers/:identifier_id/unlink" => &["id", "identifier_id"],
        _ => &[],
    }
}

async fn call(
    state: &AppState,
    meta: &'static Meta,
    ctx: &Ctx,
    args: Value,
) -> Result<Value, ToolError> {
    let tenant_id = ctx
        .scope
        .ids()
        .first()
        .copied()
        .ok_or(ToolError::NotFound)?;
    let role = role_from_door(ctx.caller.role);
    let actor = Actor {
        tenant_id,
        role,
        subject: ctx.caller.subject.clone(),
    };
    let mut args = match args {
        Value::Object(m) => m,
        Value::Null => serde_json::Map::new(),
        _ => return Err(ToolError::Invalid("arguments must be a JSON object".into())),
    };
    let params = params_of(meta.path);
    let mut bound: Vec<(&'static str, String)> = Vec::new();
    for p in params {
        let value = arg_for_param(p, &args).ok_or_else(|| {
            ToolError::Invalid(format!(
                "{} is required (a string id)",
                if *p == "identifier_id" {
                    "identifier_id"
                } else {
                    "identity_id"
                }
            ))
        })?;
        // Take the value out of the body: ids travel in the path, never in a payload.
        let used_key = if *p == "identifier_id" {
            "identifier_id"
        } else {
            [
                "id",
                "identity_id",
                "decision_id",
                "import_id",
                "legal_hold_id",
                "erasure_request_id",
                "match_review_id",
            ]
            .into_iter()
            .find(|k| args.get(*k).and_then(Value::as_str) == Some(value.as_str()))
            .unwrap_or("id")
        };
        args.remove(used_key);
        bound.push((*p, value));
    }
    let (method, body) = (meta.method, {
        if args.is_empty() {
            None
        } else if meta.method == "GET" {
            return Err(ToolError::Invalid(format!(
                "coreswift_consent_{} takes no body",
                meta.suffix
            )));
        } else {
            Some(Value::Object(args))
        }
    });
    match consent_api::run(state, &actor, method, meta.path, &bound, None, body).await {
        Ok((status, payload)) => {
            if (200..300).contains(&status) {
                Ok(json!({ "status": status, "body": payload }))
            } else if status == 404 || status == 410 {
                Err(ToolError::NotFound)
            } else if status == 403 {
                Err(ToolError::Forbidden(
                    payload
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the consent service refused this call for this role")
                        .to_string(),
                ))
            } else if status == 503 || status == 502 || status == 429 {
                Err(ToolError::Unavailable(format!(
                    "the consent service answered {status}: {}",
                    payload
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("try again shortly")
                )))
            } else {
                Err(ToolError::Invalid(format!(
                    "the consent service answered {status}: {}",
                    payload
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("invalid request")
                )))
            }
        }
        Err(CallError::Forbidden(m)) => Err(ToolError::Forbidden(m)),
        Err(CallError::BadRequest(m)) => Err(ToolError::Invalid(m)),
        Err(CallError::NotEnabled) => Err(ToolError::Unavailable(
            "The consent layer is not switched on for this account yet.".into(),
        )),
        Err(CallError::Unavailable(why)) => Err(ToolError::Unavailable(format!(
            "The consent service could not be reached, so the call was refused: {why}"
        ))),
    }
}

/// The tool names as a plain list (tests, caps census).
pub fn tool_names() -> Vec<String> {
    TOOLS
        .iter()
        .map(|m| format!("coreswift_consent_{}", m.suffix))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_route_has_a_named_tool_and_every_tool_a_route() {
        let names: HashSet<String> = tool_names().into_iter().collect();
        assert_eq!(names.len(), TOOLS.len(), "tool names are unique");
        assert_eq!(TOOLS.len(), 25);
        let routes: HashSet<(&str, &str)> = consent_api::ROUTES
            .iter()
            .map(|d| (d.method, d.path))
            .collect();
        assert_eq!(TOOLS.len(), routes.len(), "one tool per (method, route)");
        for m in TOOLS {
            assert!(m.suffix.starts_with(|c: char| c.is_ascii_lowercase()));
            assert!(
                routes.contains(&(m.method, m.path)),
                "tool {} names a path that is not a route: {}",
                m.suffix,
                m.path
            );
            let def = consent_api::ROUTES
                .iter()
                .find(|d| d.path == m.path && d.method == m.method)
                .expect("row");
            assert_eq!(
                def.method, m.method,
                "{} method must match its route",
                m.suffix
            );
            assert!(min_role(m).is_some());
            assert!(
                m.detail.to_ascii_lowercase().contains("role"),
                "{} description must name its role gate",
                m.suffix
            );
        }
    }

    #[test]
    fn admin_only_tools_stay_admin_on_the_door() {
        for suffix in [
            "merge_identities",
            "split_identity",
            "export_identity",
            "set_legal_hold",
            "release_legal_hold",
            "approve_erasure",
        ] {
            let meta = TOOLS.iter().find(|m| m.suffix == suffix).expect("tool");
            assert_eq!(
                min_role(meta),
                Some(ConsentRole::Admin),
                "{suffix} must keep the admin gate"
            );
        }
    }

    #[test]
    fn the_param_list_matches_every_route_template() {
        for m in TOOLS {
            let template_params: Vec<&str> = m
                .path
                .split('/')
                .filter_map(|s| s.strip_prefix(':'))
                .collect();
            assert_eq!(
                params_of(m.path),
                template_params.as_slice(),
                "{} param list drifted from its route template",
                m.suffix
            );
        }
    }

    #[test]
    fn suppression_lift_is_on_the_operator_tool_with_its_extra_admin_gate() {
        let meta = TOOLS
            .iter()
            .find(|m| m.suffix == "record_suppression")
            .expect("tool");
        assert_eq!(min_role(meta), Some(ConsentRole::Operator));
        assert!(meta.detail.contains("admin"));
    }

    #[test]
    fn the_connection_tools_are_four_and_keep_their_role_gates() {
        assert_eq!(CONNECTION_TOOLS.len(), 4, "status, set, rotate, disconnect");
        let names: HashSet<String> = connection_tool_names().into_iter().collect();
        assert_eq!(names.len(), 4, "connection tool names are unique");
        let status = CONNECTION_TOOLS
            .iter()
            .find(|m| m.suffix == "connection_status")
            .expect("tool");
        assert_eq!(
            status.min,
            ConsentRole::Viewer,
            "reading the state is open to every role"
        );
        for suffix in [
            "connection_set",
            "connection_rotate",
            "connection_disconnect",
        ] {
            let meta = CONNECTION_TOOLS
                .iter()
                .find(|m| m.suffix == suffix)
                .expect("tool");
            assert_eq!(
                meta.min,
                ConsentRole::Admin,
                "{suffix} must need the account administrator role"
            );
        }
    }
    #[test]
    fn the_wording_tools_are_three_and_only_the_setter_is_admin() {
        assert_eq!(WORDING_TOOLS.len(), 3, "get, set, captures");
        let names: HashSet<String> = wording_tool_names().into_iter().collect();
        assert_eq!(names.len(), 3, "wording tool names are unique");
        for m in WORDING_TOOLS {
            assert!(
                m.detail.to_ascii_lowercase().contains("role"),
                "{} description must name its role gate",
                m.suffix
            );
        }
        let setter = WORDING_TOOLS
            .iter()
            .find(|m| m.suffix == "wording_set")
            .expect("tool");
        assert_eq!(
            setter.min,
            ConsentRole::Admin,
            "changing what a person agrees to is an account administrator's change"
        );
        let reader = WORDING_TOOLS
            .iter()
            .find(|m| m.suffix == "wording_get")
            .expect("tool");
        assert_eq!(reader.min, ConsentRole::Viewer);
    }
}
