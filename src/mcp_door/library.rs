//! The template library, the playbook store and the event inbox as NAMED tools (kanban t_cf475ea4).
//!
//! Why named tools and not only the generic door: an agent that has to discover the shape of
//! `POST /api/v1/templates/:id/install` from the source is not the same product as one offered
//! `coreswift_install_template` with a schema. Every writer below re-issues the console's own handler
//! through `/api/v1`, so tenancy, validation, the plan refusal and the AMBER refusal are the ones the
//! console has — never a second implementation that can drift.
//!
//! Nothing here deletes: the no-delete registry simply never sees these names.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Map, Value};

use super::{forward, forward_get};
use crate::AppState;

pub const TOOL_READ_NAMES: [&str; 6] = [
    "coreswift_list_templates",
    "coreswift_list_playbooks",
    "coreswift_get_playbook",
    "coreswift_recent_sequence_events",
    "coreswift_event_doors",
    "coreswift_template_capacity",
];

pub const TOOL_WRITE_NAMES: [&str; 7] = [
    "coreswift_update_template",
    "coreswift_install_template",
    "coreswift_create_template_category",
    "coreswift_rename_template_category",
    "coreswift_create_playbook",
    "coreswift_save_playbook_version",
    "coreswift_record_sequence_event",
];

fn body(args: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = args.as_object() {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                out.insert((*key).to_string(), v.clone());
            }
        }
    }
    out
}

fn required(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

fn id_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    let raw = required(args, key)?;
    uuid::Uuid::parse_str(&raw).map_err(|_| {
        ToolError::Invalid(format!("{key} must be the id the API returns, not a name"))
    })?;
    Ok(raw)
}

macro_rules! tool {
    ($reg:expr, $state:expr, $spec:expr, $handler:path) => {{
        let st = $state.clone();
        $reg.with_fn($spec, move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { $handler(&st, &ctx, &args).await })
        })
    }};
}

pub fn register(reg: Registry, state: &AppState) -> Registry {
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_list_templates",
            "The workspace's template library, grouped by category row: code (MKT-01…), name, \
             goal, steps, plan tier and whether it is installed. Read this before installing \
             anything; codes are stable and names are editable."
        )
        .schema(json!({"type":"object","properties":{},"additionalProperties":false}))
        .min_role(Role::ReadOnly),
        list_templates
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_template_capacity",
            "How many sequences and playbooks this plan includes and how many are used (paused and \
             archived sequences do not count). The same numbers the console shows as 'X of Y used'."
        )
        .schema(json!({"type":"object","properties":{},"additionalProperties":false}))
        .min_role(Role::ReadOnly),
        capacity
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_update_template",
            "WRITE. Rename a template, move it to another category row, or rewrite its steps. The \
             code is stable and cannot be changed. Steps are a list of {channel, subject, body, \
             delay_days} where channel is email (default) or sms — an sms step sends body as the \
             text, carries no subject and is capped at 480 characters."
        )
        .schema(json!({
            "type":"object",
            "properties": {
                "template_id": {"type":"string","description":"The template id from coreswift_list_templates."},
                "name": {"type":"string"},
                "category_id": {"type":"string","description":"A category id from the library listing."},
                "description": {"type":"string"},
                "goal": {"type":"string"},
                "steps": {"type":"array","items":{"type":"object","properties":{
                    "channel":{"type":"string","enum":["email","sms"]},
                    "subject":{"type":"string"},"body":{"type":"string"},
                    "delay_days":{"type":"integer","minimum":0,"maximum":365},
                    "purpose":{"type":"string"}},
                    "required":["body"],"additionalProperties":false}}
            },
            "required":["template_id"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        update_template
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_install_template",
            "WRITE. Create a DRAFT sequence from a template. Nothing is sent and nobody enrolled. \
             Refused with a sentence when the template needs a higher plan or the sequence limit \
             is reached."
        )
        .schema(json!({
            "type":"object",
            "properties": {"template_id":{"type":"string"}},
            "required":["template_id"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        install_template
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_create_template_category",
            "WRITE. Add a category row to the template library (the categories are rows, so they can \
             be renamed and reordered rather than being a fixed enum)."
        )
        .schema(json!({
            "type":"object",
            "properties": {"name":{"type":"string"}},
            "required":["name"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        create_category
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_rename_template_category",
            "WRITE. Rename one category row (a vertical pack is a category row) and/or set which \
             plan may install it: min_plan_rank 0 Free, 1 Starter, 2 Professional, 3 Enterprise. \
             The install gate uses the higher of this rank and the template's own. Send a name, a \
             min_plan_rank, or both."
        )
        .schema(json!({
            "type":"object",
            "properties": {"category_id":{"type":"string"},"name":{"type":"string"},
                "min_plan_rank":{"type":"integer","minimum":0,"maximum":3}},
            "required":["category_id"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        rename_category
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_list_playbooks",
            "List the workspace's versioned playbooks with their current version, goal and step \
             count."
        )
        .schema(json!({"type":"object","properties":{},"additionalProperties":false}))
        .min_role(Role::ReadOnly),
        list_playbooks
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_get_playbook",
            "One playbook and its current definition: goal, audience rule, node graph, mandatory \
             stop conditions, variants and learnings, plus every saved version."
        )
        .schema(json!({
            "type":"object",
            "properties": {"playbook_id":{"type":"string"}},
            "required":["playbook_id"],
            "additionalProperties": false
        }))
        .min_role(Role::ReadOnly),
        get_playbook
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_create_playbook",
            "WRITE. Save a new playbook (version 1). The definition needs goal, audience_rule, \
             steps and a non-empty stop_conditions list. A graph with a cycle is refused with the \
             loop named."
        )
        .schema(json!({
            "type":"object",
            "properties": {
                "name":{"type":"string"},
                "template_code":{"type":"string"},
                "definition":{"type":"object"}
            },
            "required":["name","definition"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        create_playbook
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_save_playbook_version",
            "WRITE. Append a new immutable version to an existing playbook. Refused when the graph \
             has a cycle, and the sentence names the loop."
        )
        .schema(json!({
            "type":"object",
            "properties": {"playbook_id":{"type":"string"},"definition":{"type":"object"}},
            "required":["playbook_id","definition"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        save_playbook_version
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::write(
            "coreswift_record_sequence_event",
            "WRITE. Record one canonical event through the server-side door. A purchase-family event \
             stops every active sequence for that person (stop_reason 'purchase'); any event enrols \
             the person into every ACTIVE sequence whose trigger_event matches. Send an \
             idempotency_key so a retry writes nothing twice."
        )
        .schema(json!({
            "type":"object",
            "properties": {
                "event":{"type":"string","description":"e.g. cart.abandoned, purchase, signup.completed"},
                "email":{"type":"string"},
                "contact_id":{"type":"string"},
                "payload":{"type":"object"},
                "idempotency_key":{"type":"string"}
            },
            "required":["event"],
            "additionalProperties": false
        }))
        .min_role(Role::Workspace),
        record_event
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_recent_sequence_events",
            "The 50 most recent canonical events with their door, handled outcome and per-door \
             counts — what the console's recent-events panel shows."
        )
        .schema(json!({"type":"object","properties":{},"additionalProperties":false}))
        .min_role(Role::ReadOnly),
        recent_events
    );
    let reg = tool!(
        reg,
        state,
        ToolSpec::read(
            "coreswift_event_doors",
            "The workspace's event token and the exact shape of the three doors: the paste-in \
             snippet, the native integration URL, and the server-side API."
        )
        .schema(json!({"type":"object","properties":{},"additionalProperties":false}))
        .min_role(Role::ReadOnly),
        event_doors
    );
    reg
}

async fn list_templates(st: &AppState, ctx: &Ctx, _a: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/templates").await
}
async fn capacity(st: &AppState, ctx: &Ctx, _a: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/templates/capacity").await
}
async fn update_template(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let id = id_arg(a, "template_id")?;
    let payload = body(a, &["name", "category_id", "description", "goal", "steps"]);
    forward(
        st,
        ctx,
        "PATCH",
        &format!("v1/templates/{id}"),
        Value::Object(payload),
    )
    .await
}
async fn install_template(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let id = id_arg(a, "template_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/templates/{id}/install"),
        json!({}),
    )
    .await
}
async fn create_category(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let name = required(a, "name")?;
    forward(
        st,
        ctx,
        "POST",
        "v1/templates/categories",
        json!({"name": name}),
    )
    .await
}
async fn rename_category(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let id = id_arg(a, "category_id")?;
    let payload = body(a, &["name", "min_plan_rank"]);
    if payload.is_empty() {
        return Err(ToolError::Invalid(
            "name and/or min_plan_rank is required".into(),
        ));
    }
    forward(
        st,
        ctx,
        "PATCH",
        &format!("v1/templates/categories/{id}"),
        Value::Object(payload),
    )
    .await
}
async fn list_playbooks(st: &AppState, ctx: &Ctx, _a: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/playbooks").await
}
async fn get_playbook(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let id = id_arg(a, "playbook_id")?;
    forward_get(st, ctx, &format!("v1/playbooks/{id}")).await
}
async fn create_playbook(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let name = required(a, "name")?;
    let definition = a
        .get("definition")
        .cloned()
        .ok_or_else(|| ToolError::Invalid("definition is required".into()))?;
    let payload = body(a, &["template_code"]);
    let mut obj = payload;
    obj.insert("name".into(), Value::String(name));
    obj.insert("definition".into(), definition);
    forward(st, ctx, "POST", "v1/playbooks", Value::Object(obj)).await
}
async fn save_playbook_version(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let id = id_arg(a, "playbook_id")?;
    let definition = a
        .get("definition")
        .cloned()
        .ok_or_else(|| ToolError::Invalid("definition is required".into()))?;
    forward(
        st,
        ctx,
        "POST",
        &format!("v1/playbooks/{id}/versions"),
        json!({"definition": definition}),
    )
    .await
}
async fn record_event(st: &AppState, ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let event = required(a, "event")?;
    let payload = body(a, &["email", "contact_id", "payload", "idempotency_key"]);
    let mut obj = payload;
    obj.insert("event".into(), Value::String(event));
    forward(st, ctx, "POST", "v1/sequence-events", Value::Object(obj)).await
}
async fn recent_events(st: &AppState, ctx: &Ctx, _a: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/sequence-events").await
}
async fn event_doors(st: &AppState, ctx: &Ctx, _a: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "v1/sequence-events/doors").await
}
