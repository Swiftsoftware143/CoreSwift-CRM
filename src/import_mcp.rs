//! The "Switch to CoreSwift" upload importer as NAMED MCP tools (the fourth door).
//!
//! The wizard's screen is `/import` and its routes are `/api/imports/**` (crates/coreswift-import).
//! These six names make the same capability reachable by an API key or an agent: list what was
//! imported, read one import, upload a CSV (base64 — a JSON tool cannot send a browser form),
//! start it, let automations treat the imported contacts like any others, and undo it.
//!
//! Every call forwards to the console's own handler through `/api` re-issue, so the account comes
//! from the credential, the importer's own role check and validation still run, and there is no
//! second implementation here.
//!
//! Roles: the two reads are `Role::ReadOnly`; upload / start / release are `Role::Workspace`;
//! UNDO removes the contacts the import added, so it is `destructive` and is only registered on a
//! door whose credential may delete (`read_write_no_delete` keys are refused it at the door).

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::{forward, forward_destructive, forward_get};
use crate::AppState;

pub const IMPORT_TOOL_NAMES: [&str; 6] = [
    "coreswift_list_imports",
    "coreswift_get_import",
    "coreswift_upload_import",
    "coreswift_start_import",
    "coreswift_release_import_automations",
    "coreswift_undo_import",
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

pub fn register(reg: Registry, state: &AppState, allow_delete: bool) -> Registry {
    let reg = add_tool!(reg, state, list_spec(), list);
    let reg = add_tool!(reg, state, get_spec(), get);
    let reg = add_tool!(reg, state, upload_spec(), upload);
    let reg = add_tool!(reg, state, start_spec(), start);
    let reg = add_tool!(reg, state, release_spec(), release);
    if allow_delete {
        add_tool!(reg, state, undo_spec(), undo)
    } else {
        reg
    }
}

fn required(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

fn id_arg(args: &Value) -> Result<String, ToolError> {
    let raw = required(args, "import_id")?;
    uuid::Uuid::parse_str(&raw).map_err(|_| {
        ToolError::Invalid("import_id must be the id coreswift_list_imports returns".into())
    })?;
    Ok(raw)
}

fn list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_imports",
        "READ. The last 50 finished or interrupted 'Switch to CoreSwift' imports for this \
         workspace: how many contacts each created, updated, skipped and left as issues, whether \
         automations are still on hold for it, and whether it was undone (with how many contacts \
         were KEPT because they had been used since).",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::ReadOnly)
}

async fn list(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "imports").await
}

fn get_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_import",
        "READ. One import by its id: its status, counts, any error, whether its contacts are on \
         hold from automations, how many rows had issues and how many contacts Undo kept.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"import_id": {"type": "string", "description": "The import's id (a uuid) from coreswift_list_imports."}},
        "required": ["import_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args)?;
    forward_get(st, ctx, &format!("imports/{id}")).await
}

fn upload_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_upload_import",
        "WRITE. Upload a CSV (or .xlsx) of contacts from another CRM as a new import. Nothing is \
         imported yet: the file is matched to your fields and returned with a plan the user can \
         review. Then call coreswift_start_import with the returned id to run it. Up to 25 MB and \
         200,000 rows. Columns that look like SSNs, card numbers or passwords are left out unless \
         the user opts in. Automations stay OFF for these contacts until \
         coreswift_release_import_automations is called.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "platform": {
                "type": "string",
                "enum": ["highlevel", "hubspot", "pipedrive", "activecampaign", "mailchimp", "other"],
                "description": "Which CRM the file was exported from (sets the default tag). Use 'other' if unsure."
            },
            "filename": {"type": "string", "description": "The file's name, e.g. contacts.csv."},
            "content_base64": {"type": "string", "description": "The file's bytes as standard base64."}
        },
        "required": ["platform", "filename", "content_base64"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn upload(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let platform = required(args, "platform")?;
    let filename = required(args, "filename")?;
    let content_base64 = required(args, "content_base64")?;
    forward(
        st,
        ctx,
        "POST",
        "imports/upload",
        json!({"platform": platform, "filename": filename, "content_base64": content_base64}),
    )
    .await
}

fn start_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_start_import",
        "WRITE. Run an uploaded import with the mapping it was given (the suggested one unless the \
         user changed it on the screen). Creates/updates contacts, tags, notes and custom fields — \
         never deals or conversations. The contacts stay invisible to automations until \
         coreswift_release_import_automations is called.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"import_id": {"type": "string"}},
        "required": ["import_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn start(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args)?;
    forward(st, ctx, "POST", &format!("imports/{id}/start"), json!({})).await
}

fn release_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_release_import_automations",
        "WRITE. Let this workspace's automations treat the contacts a FINISHED import brought in \
         like any others from now on. While the hold is on, new contacts and tags from an import \
         trigger no automation; after releasing, missed enrolments are not backfilled — only what \
         happens next counts.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"import_id": {"type": "string"}},
        "required": ["import_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn release(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args)?;
    forward(st, ctx, "POST", &format!("imports/{id}/release"), json!({})).await
}

fn undo_spec() -> ToolSpec {
    ToolSpec::destructive(
        "coreswift_undo_import",
        "DELETE. Undo a finished import: remove the contacts it created, put back what it changed \
         on existing contacts, and remove tags, notes and custom fields it added when nothing \
         else uses them. A contact that has been edited or used since (any message, email, \
         booking, deal, task, call, ticket, canvas run, sale, list or score) is KEPT and counted. \
         Opt-outs always stay.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"import_id": {"type": "string"}},
        "required": ["import_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn undo(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = id_arg(args)?;
    forward_destructive(st, ctx, "POST", &format!("imports/{id}/undo"), json!({})).await
}
