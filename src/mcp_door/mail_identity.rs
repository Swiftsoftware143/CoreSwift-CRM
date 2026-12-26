//! The mail identity as NAMED MCP tools: the Business Profile record, the Signature library and the
//! tracked links that tag a contact when they are clicked (kanban t_59a1d612).
//!
//! The console routes hold all the rules — a token nobody can fill is refused, one default per
//! workspace, a link's tag set is this workspace's own, a delegate cannot point at another tenant's
//! tag. Every tool here forwards to those handlers through [`crate::mcp_door::forward`], so an agent
//! writes exactly what the screen writes and the refusals are the same sentences.
//!
//! Roles: every read is `ReadOnly`; every write is `Workspace`, so a read-only key is not offered
//! these names at all.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};

use crate::mcp_door::{forward, forward_get};
use crate::AppState;

pub const MAIL_IDENTITY_TOOL_NAMES: [&str; 9] = [
    "coreswift_get_business_profile",
    "coreswift_set_business_profile",
    "coreswift_list_signatures",
    "coreswift_create_signature",
    "coreswift_update_signature",
    "coreswift_set_default_signature",
    "coreswift_list_tracked_links",
    "coreswift_create_tracked_link",
    "coreswift_update_tracked_link",
];

fn no_args() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

pub fn register(reg: Registry, state: &AppState) -> Registry {
    // The tenant-wide anchor: what business.* and sender.* tokens will say in every message.
    let st = state.clone();
    let reg = reg.with_fn(
        get_business_profile_spec(),
        move |ctx: Ctx, _args: Value| {
            let st = st.clone();
            Box::pin(async move { forward_get(&st, &ctx, "business-profile").await })
        },
    );
    let st = state.clone();
    let reg = reg.with_fn(set_business_profile_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { forward(&st, &ctx, "PUT", "business-profile", args).await })
    });

    let st = state.clone();
    let reg = reg.with_fn(list_signatures_spec(), move |ctx: Ctx, _args: Value| {
        let st = st.clone();
        Box::pin(async move { forward_get(&st, &ctx, "signatures").await })
    });
    let st = state.clone();
    let reg = reg.with_fn(create_signature_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { forward(&st, &ctx, "POST", "signatures", args).await })
    });
    let st = state.clone();
    let reg = reg.with_fn(update_signature_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let id = id_arg(&args, "signature_id")?;
            let body = without(&args, "signature_id");
            forward(&st, &ctx, "PUT", &format!("signatures/{id}"), body).await
        })
    });
    let st = state.clone();
    let reg = reg.with_fn(
        set_default_signature_spec(),
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move {
                let id = id_arg(&args, "signature_id")?;
                forward(
                    &st,
                    &ctx,
                    "POST",
                    &format!("signatures/{id}/default"),
                    json!({}),
                )
                .await
            })
        },
    );

    let st = state.clone();
    let reg = reg.with_fn(list_tracked_links_spec(), move |ctx: Ctx, _args: Value| {
        let st = st.clone();
        Box::pin(async move { forward_get(&st, &ctx, "tracked-links").await })
    });
    let st = state.clone();
    let reg = reg.with_fn(create_tracked_link_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { forward(&st, &ctx, "POST", "tracked-links", args).await })
    });
    let st = state.clone();
    reg.with_fn(update_tracked_link_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let id = id_arg(&args, "link_id")?;
            let body = without(&args, "link_id");
            forward(&st, &ctx, "PUT", &format!("tracked-links/{id}"), body).await
        })
    })
}

/// A uuid argument, refused in words when it is not one.
fn id_arg(args: &Value, name: &str) -> Result<String, ToolError> {
    let raw = args
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolError::Invalid(format!("{name} is required")))?;
    uuid::Uuid::parse_str(raw).map_err(|_| {
        ToolError::Invalid(format!(
            "{name} must be the uuid this workspace's list returns"
        ))
    })?;
    Ok(raw.to_string())
}

/// The body for a per-id route: the id is in the path, not the payload.
fn without(args: &Value, name: &str) -> Value {
    let mut out = args.clone();
    if let Some(map) = out.as_object_mut() {
        map.remove(name);
    }
    out
}

fn get_business_profile_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_business_profile",
        "READ. The workspace's ONE business record: names, address, phone, website, support email, \
         sender name and title, calendar and review links, socials, and the logo URL. Every \
         {{business.*}} and {{sender.*}} token in a signature, email, broadcast, automation or AI \
         draft reads this row — read it before writing copy that quotes a phone number or address.",
    )
    .schema(no_args())
    .min_role(Role::ReadOnly)
}

fn set_business_profile_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_business_profile",
        "WRITE. Change the business record. Send only the fields that change — an absent field keeps \
         its value, and an empty string clears one. Changing the phone here changes it in every \
         signature, email, broadcast and automation at once, because they all read this record. \
         Returns what was saved and which onboarding fields are still missing.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "legal_name": { "type": "string" },
            "trading_name": { "type": "string" },
            "address_line1": { "type": "string" },
            "address_line2": { "type": "string" },
            "city": { "type": "string" },
            "region": { "type": "string" },
            "postal_code": { "type": "string" },
            "country": { "type": "string" },
            "phone": { "type": "string" },
            "website": { "type": "string" },
            "support_email": { "type": "string" },
            "sender_name": { "type": "string" },
            "sender_title": { "type": "string" },
            "calendar_link": { "type": "string" },
            "review_link": { "type": "string" },
            "socials": {
                "type": "object",
                "description": "facebook, instagram, linkedin, x, youtube, tiktok, google_business — each a URL. {} clears them.",
                "additionalProperties": { "type": "string" }
            }
        },
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn list_signatures_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_signatures",
        "READ. The signature LIBRARY: each named signature's text, P.S. line, P.P.S. line, logo choice, \
         and which one is the workspace default (the one the inbox and a broadcast use unless they \
         pick another). Merge tokens such as {{business.phone}} are rendered per recipient at send.",
    )
    .schema(no_args())
    .min_role(Role::ReadOnly)
}

fn create_signature_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_signature",
        "WRITE. Add a signature to the library. `body_html` may contain merge tokens from the \
         published catalogue; `ps_text` is the marketing P.S. (the call to action) and `pss_text` is \
         the optional P.P.S. (a second, softer nudge) — both support merge tokens and their links are \
         tracked per recipient; `show_logo` prints the workspace logo above the text. The FIRST \
         signature of a workspace becomes the default.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "How a person tells it apart, e.g. \"Booking desk\"." },
            "body_html": { "type": "string" },
            "ps_text": { "type": "string" },
            "pss_text": { "type": "string" },
            "show_logo": { "type": "boolean" },
            "is_default": { "type": "boolean" }
        },
        "required": ["name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn update_signature_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_signature",
        "WRITE. Edit one signature in place. Messages already written keep the wording they had.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "signature_id": { "type": "string" },
            "name": { "type": "string" },
            "body_html": { "type": "string" },
            "ps_text": { "type": "string" },
            "pss_text": { "type": "string" },
            "show_logo": { "type": "boolean" },
            "is_default": { "type": "boolean" }
        },
        "required": ["signature_id", "name"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn set_default_signature_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_set_default_signature",
        "WRITE. Make one signature the workspace default. The inbox and any broadcast that does not \
         pick its own use it; a per-automation choice still wins over it.",
    )
    .schema(json!({
        "type": "object",
        "properties": { "signature_id": { "type": "string" } },
        "required": ["signature_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn list_tracked_links_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_tracked_links",
        "READ. Every tracked link on this workspace with the tag(s) a click applies and how many times \
         it was clicked. A link's destination is rewritten per recipient at send; the click records \
         the event, applies its tags (which can start a tag-triggered automation) and then redirects.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn create_tracked_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_tracked_link",
        "WRITE. Create (or re-save) a tracked link. `category` is the link type from the catalogue (survey | offer | booking | content | download | outgoing | preference | custom) and pre-fills its default click tag when `tag_ids` is omitted. `tag_ids` is the tag set a click applies. `automation_rule_id` optionally starts an automation on a real click (entered once per contact). `completion_tag_id` / `completion_after_clicks` are the clicked-vs-completed rule. Bot/scanner clicks never tag or start automations. The same destination updates the same row; unsubscribe links are never tracked.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "target_url": { "type": "string" },
            "label": { "type": "string" },
            "category": { "type": "string", "enum": ["survey", "offer", "booking", "content", "download", "outgoing", "preference", "custom"] },
            "link_kind": { "type": "string", "enum": ["interest", "visited", "offer", "custom"] },
            "tag_ids": { "type": "array", "items": { "type": "string" } },
            "automation_rule_id": { "type": "string" },
            "completion_tag_id": { "type": "string" },
            "completion_after_clicks": { "type": "integer", "minimum": 0, "maximum": 100 },
            "bot_filter": { "type": "boolean" }
        },
        "required": ["target_url"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn update_tracked_link_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_tracked_link",
        "WRITE. Edit a tracked link's destination, label, type, tag set, start-automation or completion rule. An absent field is left alone; `tag_ids: []` clears the set (the click is still counted); automation_rule_id/completion_tag_id \"\" or \"none\" clears them.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "link_id": { "type": "string" },
            "target_url": { "type": "string" },
            "label": { "type": "string" },
            "category": { "type": "string", "enum": ["survey", "offer", "booking", "content", "download", "outgoing", "preference", "custom"] },
            "link_kind": { "type": "string", "enum": ["interest", "visited", "offer", "custom"] },
            "tag_ids": { "type": "array", "items": { "type": "string" } },
            "automation_rule_id": { "type": "string" },
            "completion_tag_id": { "type": "string" },
            "completion_after_clicks": { "type": "integer", "minimum": 0, "maximum": 100 },
            "bot_filter": { "type": "boolean" }
        },
        "required": ["link_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}
