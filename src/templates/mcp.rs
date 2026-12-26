//! The template library's NEW named MCP tools (Muse 9625): read one template, clone one, and add
//! any seeded pack this workspace is missing.
//!
//! The library's older tools — `coreswift_list_templates`, `coreswift_install_template`,
//! `coreswift_update_template`, `coreswift_rename_template_category`, `coreswift_template_capacity`
//! — live in [`crate::mcp_door::library`]. THIS module carries only the names that did not exist
//! before, and its test asserts that every name here is absent from that list: the MCP door refuses
//! to start on a duplicate tool name, so a collision is a boot failure, not a warning.
//!
//! Every tool forwards to `/api/v1/templates…` with the caller's own key, so the plan-rank gate, the
//! merge-field gate and the "install makes a draft" rule are the handler's. Nothing here activates a
//! campaign and nothing sends.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::{forward, forward_get};
use crate::AppState;

pub const TEMPLATE_TOOL_NAMES: [&str; 3] = [
    "coreswift_get_template",
    "coreswift_clone_template",
    "coreswift_refresh_template_catalogue",
];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let st = state.clone();
    let reg = reg.with_fn(get_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { get_template(&st, &ctx, args).await })
    });
    let st = state.clone();
    let reg = reg.with_fn(clone_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { clone_template(&st, &ctx, args).await })
    });
    let st = state.clone();
    reg.with_fn(refresh_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { refresh_catalogue(&st, &ctx, args).await })
    })
}

fn get_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_template",
        "READ. ONE template by id: its steps (each step says `channel`: email or sms), every merge \
         field the steps use (`merge_fields`), any field this build cannot fill (`unknown_fields` — \
         those block activation until edited), and the merge-field catalogue to choose from.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "template_id": {
                "type": "string",
                "description": "The template's id (a uuid) from coreswift_list_templates."
            }
        },
        "required": ["template_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn clone_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_clone_template",
        "WRITE. Duplicate ONE template as a NEW editable draft in this workspace (code \
         `<code>-C<n>`, name `Copy of …`). Use it before rewriting copy you want to keep, or to get a \
         second installable copy of an installed template. Creates no campaign and sends nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "template_id": {
                "type": "string",
                "description": "The template's id (a uuid) from coreswift_list_templates."
            }
        },
        "required": ["template_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn refresh_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_refresh_template_catalogue",
        "WRITE. Add any seeded template or vertical-pack category this workspace does not have yet \
         (idempotent and additive: an existing template or category is never overwritten, so an edit \
         already made wins). New rows arrive as DRAFTS. Creates no campaign and sends nothing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn template_id_arg(args: &Value) -> Result<String, ToolError> {
    let raw = args
        .get("template_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolError::Invalid("template_id is required".into()))?;
    uuid::Uuid::parse_str(raw).map_err(|_| {
        ToolError::Invalid(
            "template_id must be the id coreswift_list_templates returns, not a code or a name"
                .into(),
        )
    })?;
    Ok(raw.to_string())
}

async fn get_template(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = template_id_arg(&args)?;
    forward_get(st, ctx, &format!("v1/templates/{id}")).await
}

async fn clone_template(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = template_id_arg(&args)?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/templates/{id}/clone"),
        json!({}),
    )
    .await
}

async fn refresh_catalogue(st: &AppState, ctx: &Ctx, _args: Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "v1/templates/catalogue/refresh", json!({})).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_tool_names_are_prefixed_unique_and_never_collide_with_the_library_tools() {
        let mut seen = std::collections::HashSet::new();
        for name in TEMPLATE_TOOL_NAMES {
            assert!(
                name.starts_with("coreswift_"),
                "{name} must carry the app slug"
            );
            assert!(seen.insert(name), "{name} is listed twice");
            // The door refuses to boot on a duplicate name (measured 2026-12-26: a second
            // `coreswift_install_template` kept the app from starting), so this is a boot guard.
            assert!(
                !crate::mcp_door::library::TOOL_READ_NAMES.contains(&name)
                    && !crate::mcp_door::library::TOOL_WRITE_NAMES.contains(&name),
                "{name} already exists in mcp_door::library"
            );
        }
    }

    #[test]
    fn a_read_only_key_reads_one_template_but_cannot_clone_or_refresh() {
        assert!(Role::ReadOnly.can(get_spec().min_role));
        assert!(!Role::ReadOnly.can(clone_spec().min_role));
        assert!(!Role::ReadOnly.can(refresh_spec().min_role));
        assert!(Role::Workspace.can(clone_spec().min_role));
        assert!(Role::Workspace.can(refresh_spec().min_role));
        assert!(get_spec().annotations.read_only);
        assert!(!clone_spec().annotations.read_only);
    }
}
