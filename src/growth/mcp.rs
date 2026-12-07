//! The growth tools as NAMED MCP tools (the fourth door).
//!
//! Each one forwards to the console's own handler through the same `/api` re-issue the rest of the
//! door uses, so tenancy, validation and audit are the handler's — there is no second copy of the
//! logic here. A `read_only` key is refused by the forwarder before any handler runs.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Map, Value};

use crate::mcp_door::forward;
use crate::AppState;

pub const GROWTH_TOOL_NAMES: [&str; 20] = [
    "coreswift_create_task",
    "coreswift_deal_next_action",
    "coreswift_list_keyword_triggers",
    "coreswift_create_keyword_trigger",
    "coreswift_update_keyword_trigger",
    "coreswift_enrich_contact",
    "coreswift_fit_contact",
    "coreswift_draft_outreach",
    "coreswift_approve_outreach_draft",
    "coreswift_list_prequal_forms",
    "coreswift_create_prequal_form",
    "coreswift_list_tag_sync",
    "coreswift_set_tag_sync",
    "coreswift_city_tag_contacts",
    "coreswift_lead_attribution",
    "coreswift_list_task_templates",
    "coreswift_create_task_template",
    "coreswift_run_task_template",
    "coreswift_pipeline_forecast",
    "coreswift_client_report",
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
    let reg = add_tool!(reg, state, create_task_spec(), create_task);
    let reg = add_tool!(reg, state, next_action_spec(), next_action);
    let reg = add_tool!(reg, state, list_triggers_spec(), list_triggers);
    let reg = add_tool!(reg, state, create_trigger_spec(), create_trigger);
    let reg = add_tool!(reg, state, update_trigger_spec(), update_trigger);
    let reg = add_tool!(reg, state, enrich_spec(), enrich);
    let reg = add_tool!(reg, state, fit_spec(), fit);
    let reg = add_tool!(reg, state, draft_spec(), draft);
    let reg = add_tool!(reg, state, approve_spec(), approve);
    let reg = add_tool!(reg, state, list_prequal_spec(), list_prequal);
    let reg = add_tool!(reg, state, create_prequal_spec(), create_prequal);
    let reg = add_tool!(reg, state, list_sync_spec(), list_sync);
    let reg = add_tool!(reg, state, set_sync_spec(), set_sync);
    let reg = add_tool!(reg, state, city_spec(), city);
    let reg = add_tool!(reg, state, attribution_spec(), attribution);
    let reg = add_tool!(reg, state, list_templates_spec(), list_templates);
    let reg = add_tool!(reg, state, create_template_spec(), create_template);
    let reg = add_tool!(reg, state, run_template_spec(), run_template);
    let reg = add_tool!(reg, state, forecast_spec(), forecast);
    add_tool!(reg, state, client_report_spec(), client_report)
}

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

fn id(args: &Value, key: &str) -> Result<String, ToolError> {
    let raw = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))?;
    uuid::Uuid::parse_str(raw)
        .map_err(|_| ToolError::Invalid(format!("{key} must be the id the API returns")))?;
    Ok(raw.to_string())
}

fn required(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{key} is required")))
}

// ── 1. tasks ────────────────────────────────────────────────────────────────────────────────

fn create_task_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_task",
        "WRITE. Add one follow-up task to this workspace, optionally linked to a contact or a deal \
         and assigned to a teammate. Same writer the console's Tasks screen uses, so the row looks \
         identical however it was created.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "title": {"type": "string"},
            "notes": {"type": "string"},
            "due_date": {"type": "string", "description": "YYYY-MM-DD"},
            "due_in_days": {"type": "integer"},
            "priority": {"type": "string", "enum": ["low", "normal", "high"]},
            "contact_id": {"type": "string"},
            "opportunity_id": {"type": "string"},
            "assigned_to": {"type": "string", "description": "A user id from this workspace."}
        },
        "required": ["title"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_task(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "title")?;
    let fields = [
        "title",
        "notes",
        "due_date",
        "due_in_days",
        "priority",
        "contact_id",
        "opportunity_id",
        "assigned_to",
    ];
    forward(st, ctx, "POST", "tasks", Value::Object(body(args, &fields))).await
}

// ── 2. next best action ─────────────────────────────────────────────────────────────────────

fn next_action_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_deal_next_action",
        "READ. What to do next with one deal, decided from the deal's own state: days since the last \
         touch, days in the stage, email opens and link clicks, the lead's score and open tasks. \
         Answers an action, a sentence naming the numbers, and an urgency.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"deal_id": {"type": "string"}},
        "required": ["deal_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn next_action(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let deal = id(args, "deal_id")?;
    forward(
        st,
        ctx,
        "GET",
        &format!("growth/next-best-action/{deal}"),
        json!({}),
    )
    .await
}

// ── 3. keyword triggers ─────────────────────────────────────────────────────────────────────

fn list_triggers_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_keyword_triggers",
        "READ. The words that act on an inbound reply (for example SAMPLE) and what each one does: \
         applies a tag, moves the contact's open deal, and/or returns canned copy.",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::Workspace)
}

async fn list_triggers(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "GET", "growth/keyword-triggers", json!({})).await
}

fn create_trigger_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_keyword_trigger",
        "WRITE. Create or replace one reply trigger. A reply containing the keyword applies the tag, \
         moves the contact's newest open deal to the stage, and queues the canned reply — each part \
         is optional, but name at least one.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "keyword": {"type": "string"},
            "tag_id": {"type": "string"},
            "stage_id": {"type": "string"},
            "reply_subject": {"type": "string"},
            "reply_body": {"type": "string"}
        },
        "required": ["keyword"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_trigger(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "keyword")?;
    let fields = [
        "keyword",
        "tag_id",
        "stage_id",
        "reply_subject",
        "reply_body",
    ];
    forward(
        st,
        ctx,
        "POST",
        "growth/keyword-triggers",
        Value::Object(body(args, &fields)),
    )
    .await
}

fn update_trigger_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_keyword_trigger",
        "WRITE. Change one existing reply trigger: its keyword, the canned subject/body, or whether \
         it fires at all. The tag and the stage move it already carries are kept unless you pass new \
         ids, so pausing a rule never forces you to retype it. Same handler the console's Edit and \
         Pause buttons call.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "id": {"type": "string", "description": "The trigger id from coreswift_list_keyword_triggers."},
            "keyword": {"type": "string"},
            "tag_id": {"type": "string"},
            "stage_id": {"type": "string"},
            "reply_subject": {"type": "string"},
            "reply_body": {"type": "string"},
            "is_active": {"type": "boolean"}
        },
        "required": ["id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update_trigger(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let trigger = id(args, "id")?;
    let fields = [
        "keyword",
        "tag_id",
        "stage_id",
        "reply_subject",
        "reply_body",
        "is_active",
    ];
    forward(
        st,
        ctx,
        "PATCH",
        &format!("growth/keyword-triggers/{trigger}"),
        Value::Object(body(args, &fields)),
    )
    .await
}

// ── 4. enrichment ──────────────────────────────────────────────────────────────────────────

fn enrich_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_enrich_contact",
        "WRITE. Fill a contact's empty company details from the email domain and the workspace's own \
         company record: website from the domain, industry from a word in the domain or company \
         name, size only from a stored company record. A value already typed is never overwritten.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"contact_id": {"type": "string"}},
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn enrich(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact = id(args, "contact_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("growth/enrich/{contact}"),
        json!({}),
    )
    .await
}

// ── 5. fit scoring ─────────────────────────────────────────────────────────────────────────

fn fit_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_fit_contact",
        "WRITE. Score how well one contact fits, from its free text and capture answers (budget, \
         urgency, decision-maker title, size, industry, a refusal), and move the existing lead score \
         by the result. Answers the points, the reason in words, and the new score.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"contact_id": {"type": "string"}},
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn fit(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact = id(args, "contact_id")?;
    forward(st, ctx, "POST", &format!("growth/fit/{contact}"), json!({})).await
}

// ── 6. outreach drafts ─────────────────────────────────────────────────────────────────────

fn draft_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_draft_outreach",
        "WRITE. Draft the first touch (one message) or the onboarding sequence (three messages, \
         days 0/2/7) from the contact's own record. Drafts send nothing: a person approves one \
         before it is queued.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": {"type": "string"},
            "kind": {"type": "string", "enum": ["first_touch", "onboarding"]}
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn draft(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let contact = id(args, "contact_id")?;
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("first_touch");
    forward(
        st,
        ctx,
        "POST",
        "growth/outreach/draft",
        json!({"contact_id": contact, "kind": kind}),
    )
    .await
}

fn approve_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_approve_outreach_draft",
        "WRITE. A person's approval: queue one drafted message to the contact's own address on the \
         account's automation lane. Only a draft can be approved, and approving twice is refused.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"draft_id": {"type": "string"}},
        "required": ["draft_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn approve(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let draft = id(args, "draft_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("growth/outreach/{draft}/approve"),
        json!({}),
    )
    .await
}

// ── 7. prequalification form ───────────────────────────────────────────────────────────────

fn list_prequal_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_prequal_forms",
        "READ. The qualification forms this workspace publishes, with their public address and how \
         many answers each has received.",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::Workspace)
}

async fn list_prequal(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "GET", "growth/prequal", json!({})).await
}

fn create_prequal_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_prequal_form",
        "WRITE. Create (or replace) a public qualification form. The default is the eight questions; \
         answer_map turns an answer into a tag or a stage, for example \
         [{question:'q1',equals:'Agency',tag_id:'…'}].",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "slug": {"type": "string"},
            "title": {"type": "string"},
            "questions": {"type": "array"},
            "answer_map": {"type": "array"},
            "pipeline_id": {"type": "string"},
            "stage_id": {"type": "string"}
        },
        "required": ["slug", "title"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_prequal(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "slug")?;
    required(args, "title")?;
    let fields = [
        "slug",
        "title",
        "questions",
        "answer_map",
        "pipeline_id",
        "stage_id",
    ];
    forward(
        st,
        ctx,
        "POST",
        "growth/prequal",
        Value::Object(body(args, &fields)),
    )
    .await
}

// ── 8. per-tag sync ────────────────────────────────────────────────────────────────────────

fn list_sync_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_tag_sync",
        "READ. Every tag in this workspace with whether it pushes to a capture app (default: yes). \
         Omit app for funnelswift.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"app": {"type": "string"}},
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn list_sync(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let app = args
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("funnelswift");
    forward(
        st,
        ctx,
        "GET",
        &format!("growth/sync-tags?app={app}"),
        json!({}),
    )
    .await
}

fn set_sync_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_tag_sync",
        "WRITE. Switch ONE tag's push to a capture app on or off. The whole-list switch stays where \
         it is; this decides per tag, so one label can stay local.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "app": {"type": "string"},
            "tag_name": {"type": "string"},
            "enabled": {"type": "boolean"}
        },
        "required": ["tag_name", "enabled"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn set_sync(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "tag_name")?;
    args.get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| ToolError::Invalid("enabled must be true or false".to_string()))?;
    let fields = ["app", "tag_name", "enabled"];
    forward(
        st,
        ctx,
        "PUT",
        "growth/sync-tags",
        Value::Object(body(args, &fields)),
    )
    .await
}

// ── 9. city tagging ────────────────────────────────────────────────────────────────────────

fn city_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_city_tag_contacts",
        "WRITE. Apply the city tag to one contact, or to every contact with an address when no id is \
         given. The tag is created once per city and never duplicated.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"contact_id": {"type": "string"}},
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn city(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let fields = ["contact_id"];
    forward(
        st,
        ctx,
        "POST",
        "growth/city-tags/apply",
        Value::Object(body(args, &fields)),
    )
    .await
}

// ── 10. attribution ────────────────────────────────────────────────────────────────────────

fn attribution_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_lead_attribution",
        "WRITE. Record the campaign or click that produced a lead: utm_source/medium/campaign/term/\
         content, landing_url, referrer and click_id. One row per contact; a later capture fills \
         gaps without replacing what is known.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "contact_id": {"type": "string"},
            "utm_source": {"type": "string"},
            "utm_medium": {"type": "string"},
            "utm_campaign": {"type": "string"},
            "utm_term": {"type": "string"},
            "utm_content": {"type": "string"},
            "landing_url": {"type": "string"},
            "referrer": {"type": "string"},
            "click_id": {"type": "string"}
        },
        "required": ["contact_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn attribution(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    id(args, "contact_id")?;
    let fields = [
        "contact_id",
        "utm_source",
        "utm_medium",
        "utm_campaign",
        "utm_term",
        "utm_content",
        "landing_url",
        "referrer",
        "click_id",
    ];
    forward(
        st,
        ctx,
        "POST",
        "growth/attribution",
        Value::Object(body(args, &fields)),
    )
    .await
}

// ── 11. recurring task templates ───────────────────────────────────────────────────────────

fn list_templates_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_task_templates",
        "READ. The checklists that repeat for this workspace, their cadence, and the date each one \
         next creates its tasks.",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::Workspace)
}

async fn list_templates(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward(st, ctx, "GET", "growth/task-templates", json!({})).await
}

fn create_template_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_task_template",
        "WRITE. Create (or replace) a checklist that repeats: daily, weekly or monthly. items is a \
         list of task titles, or objects {title, priority, due_in_days}. The first run happens on \
         next_run_on (today when omitted).",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": {"type": "string"},
            "cadence": {"type": "string", "enum": ["daily", "weekly", "monthly"]},
            "items": {"type": "array"},
            "assignee_id": {"type": "string"},
            "next_run_on": {"type": "string", "description": "YYYY-MM-DD"}
        },
        "required": ["name", "cadence", "items"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn create_template(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    required(args, "name")?;
    required(args, "cadence")?;
    let fields = ["name", "cadence", "items", "assignee_id", "next_run_on"];
    forward(
        st,
        ctx,
        "POST",
        "growth/task-templates",
        Value::Object(body(args, &fields)),
    )
    .await
}

fn run_template_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_run_task_template",
        "WRITE. Run one template now: a task per item, due on its date, then the template advances by \
         its cadence. Running twice on the same date creates nothing the second time.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"template_id": {"type": "string"}},
        "required": ["template_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn run_template(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let template = id(args, "template_id")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("growth/task-templates/{template}/run"),
        json!({}),
    )
    .await
}

// ── 12. forecast ───────────────────────────────────────────────────────────────────────────

fn forecast_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_pipeline_forecast",
        "READ. Revenue forecast for one pipeline: open value per stage x that stage's historical win \
         rate, with the sample size and the fallback rule returned beside every number.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"pipeline_id": {"type": "string"}},
        "required": ["pipeline_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn forecast(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let pipeline = id(args, "pipeline_id")?;
    forward(
        st,
        ctx,
        "GET",
        &format!("growth/forecast?pipeline_id={pipeline}"),
        json!({}),
    )
    .await
}

// ── 13. client monthly report ──────────────────────────────────────────────────────────────

fn client_report_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_client_report",
        "READ. One client's month: leads by source, calls and minutes, review requests sent, and the \
         rankings of their top deals and contacts. Accepts a company id, or a contact id whose company \
         the report is about.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "client_id": {"type": "string"},
            "month": {"type": "string", "description": "YYYY-MM; the current month when omitted."}
        },
        "required": ["client_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn client_report(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let client = id(args, "client_id")?;
    let path = match args.get("month").and_then(Value::as_str) {
        Some(m) if !m.trim().is_empty() => {
            format!("growth/client-report/{client}?month={}", m.trim())
        }
        _ => format!("growth/client-report/{client}"),
    };
    forward(st, ctx, "GET", &path, json!({})).await
}
