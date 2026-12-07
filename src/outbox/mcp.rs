//! The outbox as NAMED MCP tools (the third door of David's four).
//!
//! The delivery-failure screen has its own routes (`GET /api/outbox`, `POST /api/outbox/:id/retry`) and an
//! agent could only reach them through the generic `coreswift_api` passthrough. These two names make the
//! capability discoverable and keep the argument shapes documented where a model reads them.
//!
//! Both forward to the console's own handler through [`crate::mcp_door::forward`], so the account-admin
//! gate, the status allowlist and the "a queued/succeeded job cannot be retried" refusal are the handler's
//! — never a second copy that could disagree with the screen.
//!
//! Roles: the read is `Role::ReadOnly`; the re-queue is `Role::Workspace`, so a read-only key is refused it
//! by the door's role gate and is not offered the name in `tools/list`.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::forward;
use crate::AppState;

pub const OUTBOX_TOOL_NAMES: [&str; 2] = [
    "coreswift_list_delivery_failures",
    "coreswift_retry_delivery",
];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let st = state.clone();
    let reg = reg.with_fn(list_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { list_failures(&st, &ctx, args).await })
    });
    let st = state.clone();
    reg.with_fn(retry_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { retry(&st, &ctx, args).await })
    })
}

fn list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_delivery_failures",
        "READ. What this workspace has FAILED to deliver: each outbound attempt that ran out of retries, \
         with its job type, destination, attempt count against the maximum, and the provider's last \
         error. An empty list is not ambiguous — the answer says why it is empty, so a clean workspace \
         cannot be confused with one whose deliveries were never recorded. Account admins only.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": {
                "type": "string",
                "enum": ["dead", "pending", "succeeded", "all"],
                "description": "Which jobs to list. Defaults to dead (the failures)."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 200,
                "description": "How many rows to return. Defaults to 50."
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn retry_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_retry_delivery",
        "WRITE. Put ONE failed delivery back on the queue from the start. Refused when the job is already \
         queued or in flight (that would reset the retry ladder and hammer the provider) and when it \
         already succeeded. Returns the same sentence the console's Retry button shows.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "delivery_id": {
                "type": "string",
                "description": "The delivery's id (a uuid) from coreswift_list_delivery_failures."
            }
        },
        "required": ["delivery_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn delivery_id_arg(args: &Value) -> Result<String, ToolError> {
    let raw = args
        .get("delivery_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolError::Invalid("delivery_id is required".into()))?;
    uuid::Uuid::parse_str(raw).map_err(|_| {
        ToolError::Invalid(
            "delivery_id must be the id coreswift_list_delivery_failures returns, not a recipient"
                .into(),
        )
    })?;
    Ok(raw.to_string())
}

async fn list_failures(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let mut qs = String::new();
    if let Some(status) = args.get("status").and_then(Value::as_str) {
        qs.push_str(&format!("status={status}&"));
    }
    if let Some(limit) = args.get("limit").and_then(Value::as_i64) {
        qs.push_str(&format!("limit={limit}"));
    }
    let path = format!("outbox?{qs}");
    forward(st, ctx, "GET", &path, json!({})).await
}

async fn retry(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let id = delivery_id_arg(&args)?;
    forward(st, ctx, "POST", &format!("outbox/{id}/retry"), json!({})).await
}
