//! The template library as NAMED MCP tools (Muse 9625: list / install / clone behind a workspace key).
//!
//! Every tool forwards to the console's own handler through [`crate::mcp_door::forward`], so the
//! plan-rank gate, the sequence capacity gate, the "already installed" refusal and the fact that an
//! install creates a DRAFT campaign are the handler's rules, not a second copy here. Nothing on this
//! surface activates a campaign and nothing sends.
//!
//! Roles: reads are `Role::ReadOnly`; install / clone / catalogue refresh are `Role::Workspace`, so a
//! read-only key is refused them by the door's role gate and is not offered the names at all.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::{forward, forward_get};
use crate::AppState;

pub const TEMPLATE_TOOL_NAMES: [&str; 5] = [
    "coreswift_list_templates",
    "coreswift_get_template",
    "coreswift_install_template",
    "coreswift_clone_template",
    "coreswift_refresh_template_catalogue",
];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let st = state.clone();
    let reg = reg.with_fn(list_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { list_templates(&st, &ctx, args).await })
    });
    let st = state.clone();
    let reg = reg.with_fn(get_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { get_template(&st, &ctx, args).await })
    });
    let st = state.clone();
    let reg = reg.with_fn(install_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { install_template(&st, &ctx, args).await })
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

fn list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_templates",
        "READ. This workspace's template library, grouped by category row (the base lifecycle \
         set plus any vertical packs it has: HVAC, Plumbing, Dental, Salon, Real Estate, \
         Restaurant, Legal, Courier). Every template carries its editable steps (each step says \
         `channel`: email or sms), its plan rank, and whether it is draft or installed. Also \
         returns the sequence capacity for the plan.",
    )
    .min_role(Role::ReadOnly)
}

fn get_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_template",
        "READ. ONE template by id: its steps, every merge field the steps use (`merge_fields`), \
         any field this build cannot fill (`unknown_fields` — those block activation until edited), \
         and the merge-field catalogue to choose from.",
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

fn install_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_install_template",
        "WRITE. Install ONE template into this workspace as a DRAFT campaign (its steps, including \
         any SMS steps, copied with their channel). Never activates it and never sends: the campaign \
         waits as a draft until a person activates it. Refused when the template is outside the plan \
         (a pack assigned to a higher plan), when the plan's sequence limit is reached, or when it \
         is already installed — clone it instead for a second copy.",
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

fn clone_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_clone_template",
        "WRITE. Duplicate ONE template as a NEW editable draft in this workspace (code \
         `<code>-C<n>`, name `Copy of …`). Use this before rewriting copy you want to keep, or to \
         get a second installable copy of an installed template. Creates no campaign and sends \
         nothing.",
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
         (idempotent and additive: an existing template or category is never overwritten, so any \
         edit already made wins). New rows arrive as DRAFTS. Creates no campaign and sends nothing.",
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

async fn list_templates(st: &AppState, ctx: &Ctx, _args: Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "templates").await
}

async fn get_template(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = template_id_arg(&args)?;
    forward_get(st, ctx, &format!("templates/{id}")).await
}

async fn install_template(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = template_id_arg(&args)?;
    forward(
        st,
        ctx,
        "POST",
        &format!("templates/{id}/install"),
        json!({}),
    )
    .await
}

async fn clone_template(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = template_id_arg(&args)?;
    forward(st, ctx, "POST", &format!("templates/{id}/clone"), json!({})).await
}

async fn refresh_catalogue(st: &AppState, ctx: &Ctx, _args: Value) -> Result<Value, ToolError> {
    forward(st, ctx, "POST", "templates/catalogue/refresh", json!({})).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_tool_names_are_prefixed_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for name in TEMPLATE_TOOL_NAMES {
            assert!(
                name.starts_with("coreswift_"),
                "{name} must carry the app slug"
            );
            assert!(seen.insert(name), "{name} is listed twice");
        }
    }

    #[test]
    fn a_read_only_key_lists_templates_but_cannot_install_or_clone() {
        assert!(Role::ReadOnly.can(list_spec().min_role));
        assert!(Role::ReadOnly.can(get_spec().min_role));
        assert!(!Role::ReadOnly.can(install_spec().min_role));
        assert!(!Role::ReadOnly.can(clone_spec().min_role));
        assert!(!Role::ReadOnly.can(refresh_spec().min_role));
        assert!(Role::Workspace.can(install_spec().min_role));
        assert!(Role::Workspace.can(clone_spec().min_role));
        assert!(list_spec().annotations.read_only);
        assert!(!install_spec().annotations.read_only);
    }
}
