//! The legal library as NAMED MCP tools (the fourth door).
//!
//! Each one forwards to the console's own handler through the same `/api` re-issue the rest of the
//! door uses ([`crate::mcp_door::forward`]), so validation, tenancy and the admin role check are
//! the handler's — there is no second copy of the logic here.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Map, Value};

use crate::mcp_door::{forward, forward_destructive, forward_get};
use crate::AppState;

pub const LEGAL_TOOL_NAMES: [&str; 7] = [
    "coreswift_list_legal_documents",
    "coreswift_get_legal_document",
    "coreswift_set_legal_document",
    "coreswift_set_legal_override",
    "coreswift_clear_legal_override",
    "coreswift_set_legal_surface_override",
    "coreswift_clear_legal_surface_override",
];

macro_rules! add_tool {
    ($reg:expr, $state:expr, $spec:expr, $handler:path) => {{
        let st = $state.clone();
        $reg.with_fn($spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { $handler(&st, &ctx, &args).await })
        })
    }};
}

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let reg = add_tool!(reg, state, list_spec(), list);
    let reg = add_tool!(reg, state, get_spec(), get);
    let reg = add_tool!(reg, state, set_spec(), set);
    let reg = add_tool!(reg, state, override_spec(), set_override);
    let reg = add_tool!(reg, state, clear_spec(), clear_override);
    let reg = add_tool!(reg, state, surface_set_spec(), set_surface_override);
    add_tool!(reg, state, surface_clear_spec(), clear_surface_override)
}

fn required(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

fn picked(args: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = args.as_object() {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                if !v.is_null() {
                    out.insert((*key).to_string(), v.clone());
                }
            }
        }
    }
    out
}

fn list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_legal_documents",
        "READ. This account's legal library: the campaign rules/terms, privacy policy, reward \
         terms and contact/acknowledgement line stored once and inherited by every campaign and \
         lead-capture form. Also says whether this account is presented a link or a pop-up.",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::ReadOnly)
}

async fn list(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "legal-library/documents").await
}

fn get_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_legal_document",
        "READ. One account default from the legal library by its key: campaign_rules, \
         privacy_policy, reward_terms or contact_terms.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "doc_key": {"type": "string", "description": "campaign_rules, privacy_policy, reward_terms or contact_terms"}
        },
        "required": ["doc_key"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let key = required(args, "doc_key")?;
    forward_get(st, ctx, &format!("legal-library/documents/{key}")).await
}

fn set_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_legal_document",
        "WRITE. Store ONE account-level legal document once (admin only). Every campaign and \
         form still pointing at the account default shows the new text immediately; an item with \
         its own override keeps the override.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "doc_key": {"type": "string"},
            "title": {"type": "string"},
            "body": {"type": "string"},
            "ack_line": {"type": "string", "description": "Acknowledgement sentence beside the action; empty clears it."},
            "is_published": {"type": "boolean"}
        },
        "required": ["doc_key", "body"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let key = required(args, "doc_key")?;
    required(args, "body")?;
    let fields = picked(args, &["title", "body", "ack_line", "is_published"]);
    forward(
        st,
        ctx,
        "PUT",
        &format!("legal-library/documents/{key}"),
        Value::Object(fields),
    )
    .await
}

fn override_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_legal_override",
        "WRITE. Override ONE legal document for ONE item (a prequal_form or a campaign). \
         Everything else on that item still inherits the account default. The inherited text is \
         not copied into the item — only the override is stored.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "item_kind": {"type": "string", "description": "prequal_form or campaign"},
            "item_id": {"type": "string"},
            "doc_key": {"type": "string"},
            "title": {"type": "string"},
            "body": {"type": "string"},
            "ack_line": {"type": "string"}
        },
        "required": ["item_kind", "item_id", "doc_key", "body"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_override(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let kind = required(args, "item_kind")?;
    let id = required(args, "item_id")?;
    let key = required(args, "doc_key")?;
    required(args, "body")?;
    let fields = picked(args, &["title", "body", "ack_line"]);
    forward(
        st,
        ctx,
        "PUT",
        &format!("legal-library/items/{kind}/{id}/override/{key}"),
        Value::Object(fields),
    )
    .await
}

fn clear_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_clear_legal_override",
        "WRITE. Remove ONE item's legal override so the item follows the account default again.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "item_kind": {"type": "string", "description": "prequal_form or campaign"},
            "item_id": {"type": "string"},
            "doc_key": {"type": "string"}
        },
        "required": ["item_kind", "item_id", "doc_key"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn clear_override(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let kind = required(args, "item_kind")?;
    let id = required(args, "item_id")?;
    let key = required(args, "doc_key")?;
    forward_destructive(
        st,
        ctx,
        "DELETE",
        &format!("legal-library/items/{kind}/{id}/override/{key}"),
        json!({}),
    )
    .await
}

fn surface_set_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_legal_surface_override",
        "WRITE. Set an EXPLICIT override for ONE consumer surface only (email_footer, \
         sms_legal_line, landing_page_footer, consent_banner, checkout_ack, campaign_terms, \
         privacy_notice, reward_terms, affiliate_disclosure, gdpr). Without an override the \
         surface reads the account default for its document kind.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "surface": {"type": "string"},
            "title": {"type": "string"},
            "body": {"type": "string"},
            "ack_line": {"type": "string"}
        },
        "required": ["surface", "body"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_surface_override(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let surface = required(args, "surface")?;
    required(args, "body")?;
    let fields = picked(args, &["title", "body", "ack_line"]);
    forward(
        st,
        ctx,
        "PUT",
        &format!("legal-library/surfaces/{surface}"),
        Value::Object(fields),
    )
    .await
}

fn surface_clear_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_clear_legal_surface_override",
        "WRITE. Remove one surface's explicit override so it follows the account default again.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "surface": {"type": "string"}
        },
        "required": ["surface"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn clear_surface_override(
    st: &AppState,
    ctx: &Ctx,
    args: &Value,
) -> Result<Value, ToolError> {
    let surface = required(args, "surface")?;
    forward_destructive(
        st,
        ctx,
        "DELETE",
        &format!("legal-library/surfaces/{surface}"),
        json!({}),
    )
    .await
}
