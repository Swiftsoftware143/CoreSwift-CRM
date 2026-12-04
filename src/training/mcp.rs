//! The training library as NAMED MCP tools (the fourth door).
//!
//! David (2026-12-04): *"all these updates could be handled through the API and MCP correct."* The
//! API answered yes and the MCP door only offered the generic `coreswift_api` passthrough, which
//! makes an agent read the source to discover the route. These three names are the training screen's
//! own actions, discovered from `tools/list` like every other capability.
//!
//! Each one forwards to the console's own handler through the same `/api` re-issue the rest of the
//! door uses ([`crate::mcp_door::forward`]), so the entitlement check, the object-key pinning, the
//! 180-second pre-signed link and the mint log are the handler's — there is no second copy of the
//! logic here and no way for the two doors to disagree.
//!
//! Roles: the two reads are `Role::ReadOnly` (a read-only key may read training), the progress
//! writer is `Role::Workspace` (a read-only key is refused before any handler runs, and is not even
//! offered the name in `tools/list`).

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::forward;
use crate::AppState;

pub const TRAINING_TOOL_NAMES: [&str; 3] = [
    "coreswift_list_training_videos",
    "coreswift_training_link",
    "coreswift_record_watch_progress",
];

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let reg = {
        let st = state.clone();
        reg.with_fn(training_videos_spec(), move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { list_videos(&st, &ctx, args).await })
        })
    };
    let reg = {
        let st = state.clone();
        reg.with_fn(training_link_spec(), move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { training_link(&st, &ctx, args).await })
        })
    };
    let st = state.clone();
    reg.with_fn(watch_progress_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { record_watch_progress(&st, &ctx, args).await })
    })
}

/// The video id, refused by name when it is missing rather than forwarded as a 404 the model cannot
/// learn from. The route itself parses the uuid and answers with its own sentence.
fn video_id_arg(args: &Value) -> Result<String, ToolError> {
    args.get("video_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid("video_id is required".into()))
}

fn training_videos_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_training_videos",
        "READ. The training catalogue this workspace's plan includes: each lesson's title, \
         description, length and this account's own watch position and completed flag. No video URL \
         is minted here (a listing must not write twenty mint-log rows) — ask \
         `coreswift_training_link` for the one lesson you are about to play. A plan without the \
         training module answers with the app's own refusal sentence, not an empty library.",
    )
    .min_role(Role::ReadOnly)
}

fn training_link_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_training_link",
        "READ. A short-lived (180 s) pre-signed URL for ONE training video in this workspace's \
         catalogue. Only an entitled account gets a link; a lesson belonging to another product \
         answers not found. Nothing about the bucket is public: the link is the only way a byte is \
         fetched, and the app logs who asked. Fetch it when the user is about to watch, not in \
         advance, and do not store or reuse it after it expires.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "video_id": {
                "type": "string",
                "description": "The lesson id (a uuid) from coreswift_list_training_videos."
            }
        },
        "required": ["video_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn watch_progress_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_record_watch_progress",
        "WRITE. Record how far the viewer got in one training video, as the training screen does \
         when it saves. The furthest position is kept (rewinding never erases that a lesson was \
         watched) and a lesson can be marked completed. Scoped to this account's acting user; a \
         position past the lesson's own length is clamped so the catalogue can never read over \
         100%.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "video_id": {
                "type": "string",
                "description": "The lesson id (a uuid) from coreswift_list_training_videos."
            },
            "position_seconds": {
                "type": "integer",
                "minimum": 0,
                "description": "Where the viewer is now, in seconds."
            },
            "completed": {
                "type": "boolean",
                "description": "True when the lesson has been watched to the end. Omit for a plain position save."
            }
        },
        "required": ["video_id", "position_seconds"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn list_videos(st: &AppState, ctx: &Ctx, _args: Value) -> Result<Value, ToolError> {
    forward(st, ctx, "GET", "training/videos", json!({})).await
}

async fn training_link(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let video_id = video_id_arg(&args)?;
    forward(
        st,
        ctx,
        "GET",
        &format!("training/{video_id}/link"),
        json!({}),
    )
    .await
}

async fn record_watch_progress(st: &AppState, ctx: &Ctx, args: Value) -> Result<Value, ToolError> {
    let video_id = video_id_arg(&args)?;
    let position = args
        .get("position_seconds")
        .and_then(Value::as_i64)
        .ok_or_else(|| ToolError::Invalid("position_seconds is required".into()))?;
    let mut body = json!({ "position_seconds": position });
    if let Some(done) = args.get("completed").and_then(Value::as_bool) {
        body["completed"] = json!(done);
    }
    forward(
        st,
        ctx,
        "POST",
        &format!("training/{video_id}/progress"),
        body,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn training_tool_names_are_prefixed_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for name in TRAINING_TOOL_NAMES {
            assert!(
                name.starts_with("coreswift_"),
                "{name} must carry the app slug"
            );
            assert!(seen.insert(name), "{name} is listed twice");
        }
    }

    #[test]
    fn the_two_reads_admit_a_read_only_key_and_the_writer_does_not() {
        // A read-only key is Role::ReadOnly; `can` is the same gate the transport applies.
        assert!(Role::ReadOnly.can(training_videos_spec().min_role));
        assert!(Role::ReadOnly.can(training_link_spec().min_role));
        assert!(Role::Workspace.can(watch_progress_spec().min_role));
        assert!(
            !Role::ReadOnly.can(watch_progress_spec().min_role),
            "a read-only key must be refused the progress writer"
        );
    }

    #[test]
    fn only_the_writer_is_annotated_as_a_write() {
        assert!(training_videos_spec().annotations.read_only);
        assert!(training_link_spec().annotations.read_only);
        assert!(!watch_progress_spec().annotations.read_only);
    }
}
