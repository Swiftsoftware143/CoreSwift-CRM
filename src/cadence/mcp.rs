//! The behavioural cadence as NAMED MCP tools (the fourth door).
//!
//! David (2026-12-04): *"all these updates could be handled through the API and MCP correct."* The
//! cadence screen has its own routes (`GET /api/cadence`, `PATCH /api/cadence/steps/:id`) and, until
//! now, an agent could only reach them through the generic `coreswift_api` passthrough. These two
//! names make the capability discoverable and keep the argument shapes documented where a model
//! reads them.
//!
//! Both forward to the console's own handler through [`crate::mcp_door::forward`], so the scope
//! (`trigger_config->>'default_cadence' = 'true'` — a customer's own automation rule is never
//! touched), the 1–90 day validation and the "pausing cancels what the step has waiting" behaviour
//! are the handler's, not a second copy.
//!
//! Roles: the read is `Role::ReadOnly`; the retime/pause writer is `Role::Workspace`, so a read-only
//! key is refused it by the door's role gate and is not offered the name in `tools/list`.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::forward;
use crate::AppState;

pub const CADENCE_TOOL_NAMES: [&str; 2] = ["coreswift_list_cadence", "coreswift_set_cadence_step"];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let reg = {
        let st = state.clone();
        reg.with_fn(cadence_spec(), move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { list_cadence(&st, &ctx, args).await })
        })
    };
    let st = state.clone();
    reg.with_fn(set_step_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { set_step(&st, &ctx, args).await })
    })
}

fn cadence_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_cadence",
        "READ. The default follow-up cadence running on this workspace: each step's id, when it \
         fires, what it does, whether it is active, how many times it has run and when it last ran, \
         plus what is queued and what has fired recently (with the contact's name). Every seeded \
         step is a rule and costs no AI credits — each row says so. Works on every plan, including \
         a brand-new workspace with no paid module.",
    )
    .min_role(Role::ReadOnly)
}

fn set_step_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_cadence_step",
        "WRITE. Pause or resume ONE default cadence step, and/or change how long it waits. Only the \
         four seeded steps are reachable — a customer-authored automation rule is refused with a \
         sentence naming where it is edited. Pausing a step also cancels the follow-ups it has \
         waiting, so a paused step cannot fire anyway. Only the two time-based steps have a wait to \
         change; the event-driven ones refuse a `days` value and say why.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "step_id": {
                "type": "string",
                "description": "The step's id (a uuid) from coreswift_list_cadence."
            },
            "is_active": {
                "type": "boolean",
                "description": "false pauses the step and cancels its queued follow-ups; true resumes it. Omit to leave it as it is."
            },
            "days": {
                "type": "integer",
                "minimum": 1,
                "maximum": 90,
                "description": "The wait, in days, for a time-based step (the no-reply nudge or the win-back). Omit to leave it as it is."
            }
        },
        "required": ["step_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn step_id_arg(args: &Value) -> Result<String, ToolError> {
    let raw = args
        .get("step_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolError::Invalid("step_id is required".into()))?;
    uuid::Uuid::parse_str(raw).map_err(|_| {
        ToolError::Invalid(
            "step_id must be the id coreswift_list_cadence returns, not a name".into(),
        )
    })?;
    Ok(raw.to_string())
}

async fn list_cadence(st: &AppState, ctx: &Ctx, _args: Value) -> Result<Value, ToolError> {
    forward(st, ctx, "GET", "cadence", json!({})).await
}

async fn set_step(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let step_id = step_id_arg(&args)?;
    // Only the fields the caller actually set are sent: the handler reads `Option`s, so an absent
    // key must stay absent rather than become a null that reads as "unpause".
    let mut body = serde_json::Map::new();
    if let Some(active) = args.get("is_active").and_then(Value::as_bool) {
        body.insert("is_active".to_string(), json!(active));
    }
    if let Some(days) = args.get("days").and_then(Value::as_i64) {
        body.insert("days".to_string(), json!(days));
    }
    if body.is_empty() {
        return Err(ToolError::Invalid(
            "nothing to change: set is_active and/or days".into(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("cadence/steps/{step_id}"),
        Value::Object(body),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_tool_names_are_prefixed_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for name in CADENCE_TOOL_NAMES {
            assert!(
                name.starts_with("coreswift_"),
                "{name} must carry the app slug"
            );
            assert!(seen.insert(name), "{name} is listed twice");
        }
    }

    #[test]
    fn a_read_only_key_reads_the_cadence_but_cannot_change_it() {
        assert!(Role::ReadOnly.can(cadence_spec().min_role));
        assert!(!Role::ReadOnly.can(set_step_spec().min_role));
        assert!(Role::Workspace.can(set_step_spec().min_role));
        assert!(cadence_spec().annotations.read_only);
        assert!(!set_step_spec().annotations.read_only);
    }
}
