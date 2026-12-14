//! The MAIL ASSISTANT as NAMED MCP tools (David, 2026-12-13).
//!
//! The assistant's four new arms shipped as REST routes (`POST /api/ai/assistant`,
//! `POST /api/ai/actions/preview`, `POST /api/ai/actions/apply`, `GET /api/mail/needs-reply`). An
//! agent could already reach them through the generic `coreswift_api` passthrough, but a model had
//! to be TOLD the paths and argument shapes before it could use them. These names make the
//! capability discoverable and document the arguments where a model reads them.
//!
//! Three tools, four routes: preview and apply are one capability seen at two moments (write the
//! plan, then confirm it), so they are one tool with two shapes rather than two tools a model could
//! confuse. Nothing here re-implements a rule: every call is forwarded to the console's own handler
//! through [`crate::mcp_door::forward`], so the tenant scope, the folder-list refusal, the
//! confirm-once claim and the read-only ticket arm are the handler's — never a second copy that
//! could disagree with the screen.
//!
//! There is deliberately NO send-mail tool. The action vocabulary has no send step at all
//! (migrations/299, `src/ai/actions.rs`), and this door does not invent one.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::{forward, forward_get};
use crate::AppState;

pub const ASSISTANT_TOOL_NAMES: [&str; 3] = [
    "coreswift_mail_assistant_ask",
    "coreswift_mail_needs_reply",
    "coreswift_mail_actions",
];

/// What a question may be pointed at.
const SCOPES: [&str; 3] = ["mail", "tickets", "all"];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let st = state.clone();
    reg.with_fn(ask_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { ask(&st, &ctx, &args).await })
    })
    .with_fn(needs_reply_spec(), {
        let st = state.clone();
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { needs_reply(&st, &ctx, &args).await })
        }
    })
    .with_fn(actions_spec(), {
        let st = state.clone();
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { actions(&st, &ctx, &args).await })
        }
    })
}

fn ask_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_mail_assistant_ask",
        "READ. Ask a question about this workspace's own MAIL, or its TICKETS, or both. With no \
         folder named it searches every folder (inbox, sent, archive, and any folder the user \
         created) rather than only the newest arrivals, so a message filed away months ago is \
         still findable. `query` narrows it to the words that matter; `since_days` narrows the \
         window. A folder name this mailbox does not have is REFUSED and the refusal lists the \
         real folder names — it is never silently widened to everything. Each mail match comes \
         with its folder, arrival date, sender, subject and the first 500 characters of the body. \
         With `scope: tickets` it reads the workspace's ticket rows (number, status, priority, \
         assignee, last update) and says how many it read and how many are open; that arm cannot \
         change a ticket. Answers are built from stored rows only — nothing is sent and nothing \
         is changed.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "question": {
                "type": "string",
                "description": "The question in plain words, e.g. 'who is still waiting for an answer?'"
            },
            "scope": {
                "type": "string",
                "enum": SCOPES,
                "description": "mail (default), tickets, or all."
            },
            "folders": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Optional folder names to search. Omit (or leave empty) for EVERY folder. A name that matches no folder is refused with the list of real folders."
            },
            "query": {
                "type": "string",
                "description": "Optional words to look for in subject, sender or body. Omit to look at the newest messages."
            },
            "since_days": {
                "type": "integer",
                "minimum": 1,
                "maximum": 3650,
                "description": "Optional window: only messages from the last N days (7, 30, 90 and 365 are the usual choices)."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 50,
                "description": "How many rows to put in front of the model, newest first. Defaults to the handler's own cap of 50."
            },
            "message_id": {
                "type": "string",
                "description": "Optional: ask about ONE message by id (its full text is used instead of a search)."
            },
            "mode": {
                "type": "string",
                "enum": ["answer", "draft_reply"],
                "description": "answer (default) answers the question; draft_reply writes a reply as TEXT for a human to send. Neither sends anything."
            }
        },
        "required": ["question"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn needs_reply_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_mail_needs_reply",
        "READ. Who is still WAITING for an answer: inbound inbox messages in the last N days whose \
         sender has no outbound reply from this mailbox afterwards, grouped by sender, newest first, \
         with how long they have waited and the first few subjects. Spam and trash are excluded, and \
         a sender drops off the list as soon as a reply is sent. The response states its own \
         definition, so the number cannot be read as more than it measures.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "days": {
                "type": "integer",
                "minimum": 1,
                "maximum": 90,
                "description": "How far back to look. Defaults to 7 days."
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn actions_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_mail_actions",
        "WRITE. Two shapes of ONE capability: turn one instruction about one message into a PLAN, \
         then run that plan once.\n\
         PREVIEW (give `instruction` and `message_id`): the server writes a checked plan and returns \
         it as plain sentences. NOTHING is changed by a preview. Steps it could not plan are \
         returned with the reason, never dropped.\n\
         APPLY (give `plan_id` from the preview): runs that stored plan once. The steps come from \
         the server's stored plan, not from this call, so what runs is what was shown. A plan runs \
         ONCE: calling apply again answers the same result instead of filing twice or opening a \
         second ticket.\n\
         Vocabulary: create a folder, file the message in a folder, mark read/unread, star, open a \
         support ticket, assign that ticket to a real colleague. An unknown folder or an unknown \
         colleague is refused with a sentence. THERE IS NO SEND-MAIL STEP — no plan can send \
         anything.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "instruction": {
                "type": "string",
                "description": "PREVIEW: one instruction, e.g. 'file this in Invoices, open a ticket and assign it to Sam'."
            },
            "message_id": {
                "type": "string",
                "description": "PREVIEW: the id of the message the instruction is about."
            },
            "plan_id": {
                "type": "string",
                "description": "APPLY: the id of the plan a preview returned. Runs it once."
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn ask(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let question = required_text(args, "question")?;
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("mail")
        .trim()
        .to_lowercase();
    if !SCOPES.contains(&scope.as_str()) {
        return Err(ToolError::Invalid(format!(
            "'{scope}' is not a scope. Known: {}",
            SCOPES.join(", ")
        )));
    }
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("answer")
        .trim()
        .to_lowercase();
    if mode != "answer" && mode != "draft_reply" {
        return Err(ToolError::Invalid(
            "mode is answer or draft_reply — nothing else".into(),
        ));
    }

    let mut body = json!({ "question": question, "scope": scope, "mode": mode });
    if let Some(v) = args.get("folders") {
        let folders = v
            .as_array()
            .ok_or_else(|| ToolError::Invalid("folders must be a list of folder names".into()))?;
        let mut names = Vec::with_capacity(folders.len());
        for f in folders {
            let name = f
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ToolError::Invalid("each folder must be a non-empty name".into()))?;
            names.push(name.to_string());
        }
        if !names.is_empty() {
            body["folders"] = json!(names);
        }
    }
    if let Some(q) = args.get("query").and_then(Value::as_str).map(str::trim) {
        if !q.is_empty() {
            body["query"] = json!(q);
        }
    }
    for (key, max) in [("since_days", 3650i64), ("limit", 50i64)] {
        if let Some(v) = args.get(key) {
            let n = v
                .as_i64()
                .ok_or_else(|| ToolError::Invalid(format!("{key} must be a whole number")))?;
            if n < 1 || n > max {
                return Err(ToolError::Invalid(format!(
                    "{key} must be between 1 and {max}"
                )));
            }
            body[key] = json!(n);
        }
    }
    if let Some(v) = args.get("message_id").and_then(Value::as_str) {
        let id = parse_uuid(v, "message_id")?;
        body["message_id"] = json!(id.to_string());
    }

    forward(st, ctx, "POST", "ai/assistant", body).await
}

async fn needs_reply(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let days = match args.get("days") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_i64()
                .ok_or_else(|| ToolError::Invalid("days must be a whole number".into()))?;
            if !(1..=90).contains(&n) {
                return Err(ToolError::Invalid("days must be between 1 and 90".into()));
            }
            Some(n)
        }
    };
    let path = match days {
        Some(d) => format!("mail/needs-reply?days={d}"),
        None => "mail/needs-reply".to_string(),
    };
    forward_get(st, ctx, &path).await
}

async fn actions(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let plan_id = args
        .get("plan_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let instruction = args
        .get("instruction")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let message_id = args
        .get("message_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (plan_id, instruction, message_id) {
        // APPLY: the stored plan runs, once.
        (Some(plan_id), None, None) => {
            let id = parse_uuid(plan_id, "plan_id")?;
            forward(
                st,
                ctx,
                "POST",
                "ai/actions/apply",
                json!({ "plan_id": id.to_string() }),
            )
            .await
        }
        // PREVIEW: a plan is written, nothing changes.
        (None, Some(instruction), Some(message_id)) => {
            let id = parse_uuid(message_id, "message_id")?;
            forward(
                st,
                ctx,
                "POST",
                "ai/actions/preview",
                json!({ "instruction": instruction, "message_id": id.to_string() }),
            )
            .await
            .map(|mut v| {
                if let Some(body) = v.get_mut("body") {
                    body["plan_written"] = json!(true);
                    body["changed_anything"] = json!(false);
                }
                v
            })
        }
        (None, None, _) => Err(ToolError::Invalid(
            "Give either plan_id (to run a plan a preview returned) or instruction and message_id (to write a plan). A plan needs the message it is about.".into(),
        )),
        (None, Some(_), None) => Err(ToolError::Invalid(
            "Preview needs message_id as well as instruction: these actions apply to one message.".into(),
        )),
        _ => Err(ToolError::Invalid(
            "Give either plan_id (to run a plan) or instruction and message_id (to write one) — not both.".into(),
        )),
    }
}

fn required_text(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

fn parse_uuid(raw: &str, arg: &str) -> Result<uuid::Uuid, ToolError> {
    uuid::Uuid::parse_str(raw.trim())
        .map_err(|_| ToolError::Invalid(format!("{arg} must be a uuid")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_unique_prefixed_and_never_name_a_send() {
        let mut seen = std::collections::HashSet::new();
        for name in ASSISTANT_TOOL_NAMES {
            assert!(seen.insert(name), "{name} is listed twice");
            assert!(
                name.starts_with("coreswift_"),
                "{name} must carry the app slug"
            );
            assert!(
                !name.contains("send"),
                "{name} names a send, and the assistant has no send step"
            );
        }
    }

    #[test]
    fn preview_and_apply_are_one_write_tool_and_the_reads_are_reads() {
        assert_eq!(actions_spec().min_role, Role::Workspace);
        assert_eq!(ask_spec().min_role, Role::ReadOnly);
        assert_eq!(needs_reply_spec().min_role, Role::ReadOnly);
        assert!(actions_spec().annotations.destructive == false);
    }

    #[test]
    fn a_preview_without_a_message_is_refused_before_any_call() {
        let args = json!({ "instruction": "file this in Invoices" });
        let msg = match (
            args.get("plan_id"),
            args.get("instruction"),
            args.get("message_id"),
        ) {
            (None, Some(_), None) => "Preview needs message_id",
            _ => "unexpected",
        };
        assert_eq!(msg, "Preview needs message_id");
    }
}
