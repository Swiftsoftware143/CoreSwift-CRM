//! Failed EMAIL sends as a NAMED MCP tool (the third door of David's four).
//!
//! The console has a "Failed email sends" panel and the API has `?status=`; an agent could still only
//! reach those rows through the generic `coreswift_api` passthrough. This name makes the capability
//! discoverable and documents the argument shapes where a model reads them.
//!
//! It is a READ and deliberately nothing else. `api_proxy::DENIED_CALLS` refuses
//! `POST comms/messages/*/retry` for every forwarding door, because re-queueing a failed send hands it
//! back to the transport — the send arm one step removed (kanban t_c4fe7851). A person presses Retry in
//! Monitoring > Failed email sends; a model may report the failure and its reason.
//!
//! The read forwards to the console's own handler through [`crate::mcp_door::forward_get`], so the
//! tenant scope, the status allowlist and the empty-page refusal are the handler's — never a second
//! copy that could disagree with the screen.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::forward_get;
use crate::AppState;

pub const EMAIL_FAILURE_TOOL_NAMES: [&str; 1] = ["coreswift_list_email_failures"];

/// The statuses a message can hold, plus `all` (which the handler spells as an absent filter).
const STATUSES: [&str; 8] = [
    "failed",
    "suppressed",
    "queued",
    "sending",
    "pending",
    "sent",
    "cancelled",
    "all",
];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let st = state.clone();
    reg.with_fn(spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { list_failures(&st, &ctx, &args).await })
    })
}

fn spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_email_failures",
        "READ. Every EMAIL this workspace tried to send that did not go out: recipient, subject, \
         status, when it was attempted and the mail provider's own sentence for why it failed. \
         Defaults to the rows a person can act on (failed), newest first. A row already withheld \
         (suppressed) is one the address gate refused on purpose — retrying it would produce the \
         same refusal, so send a new message to a corrected address instead. You cannot re-send from \
         here: a failed email is re-queued only by a person pressing Retry in Monitoring > Failed \
         email sends.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "status": {
                "type": "string",
                "enum": STATUSES,
                "description": "Which email rows to list. Defaults to failed (the actionable ones). \
                                'all' means every status."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 200,
                "description": "How many rows to return, newest first. Defaults to 50."
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn list_failures(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let status = args
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("failed");
    if !STATUSES.contains(&status) {
        return Err(ToolError::Invalid(format!(
            "'{status}' is not a message status. Known: {}",
            STATUSES.join(", ")
        )));
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(50)
        .clamp(1, 200);
    let mut path = format!("comms/messages?channel=email&per_page={limit}");
    if status != "all" {
        path.push_str("&status=");
        path.push_str(status);
    }
    forward_get(st, ctx, &path).await
}
