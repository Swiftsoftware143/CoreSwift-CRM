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

pub const MAIL_IDENTITY_TOOL_NAMES: [&str; 19] = [
    "coreswift_get_business_profile",
    "coreswift_set_business_profile",
    "coreswift_list_signatures",
    "coreswift_create_signature",
    "coreswift_update_signature",
    "coreswift_set_default_signature",
    "coreswift_list_tracked_links",
    "coreswift_create_tracked_link",
    "coreswift_update_tracked_link",
    // The link-type catalogue + click detail (migration 332, §5) and the automation rules the
    // console's trigger/action builder already writes — named tools instead of the generic proxy.
    "coreswift_list_link_clicks",
    "coreswift_list_link_catalog",
    "coreswift_update_link_category",
    "coreswift_create_link_category",
    "coreswift_list_automation_rules",
    "coreswift_list_automation_calendar_options",
    "coreswift_create_automation_rule",
    "coreswift_update_automation_rule",
    // kanban t_1f2acf89: the automation preset library (12 types + the account's own presets)
    "coreswift_list_automation_presets",
    "coreswift_save_automation_preset",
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
    let reg = reg.with_fn(update_tracked_link_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let id = id_arg(&args, "link_id")?;
            let body = without(&args, "link_id");
            forward(&st, &ctx, "PUT", &format!("tracked-links/{id}"), body).await
        })
    });

    let st = state.clone();
    let reg = reg.with_fn(list_link_clicks_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let id = id_arg(&args, "link_id")?;
            let limit = args.get("limit").and_then(Value::as_u64);
            let mut body = forward_get(&st, &ctx, &format!("tracked-links/{id}/clicks")).await?;
            if let (Some(limit), Some(inner)) = (limit, body.get_mut("body")) {
                if let Some(contacts) = inner.get_mut("contacts").and_then(Value::as_array_mut) {
                    contacts.truncate(limit as usize);
                }
            }
            Ok(body)
        })
    });

    let st = state.clone();
    let reg = reg.with_fn(list_link_catalog_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let path = match args.get("include_disabled").and_then(Value::as_bool) {
                Some(true) => "tracked-links/catalog?include_disabled=true".to_string(),
                _ => "tracked-links/catalog".to_string(),
            };
            forward_get(&st, &ctx, &path).await
        })
    });

    let st = state.clone();
    let reg = reg.with_fn(update_link_category_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move {
            let slug = required(&args, "slug")?;
            let body = without(&args, "slug");
            forward(
                &st,
                &ctx,
                "PATCH",
                &format!("tracked-links/catalog/{slug}"),
                body,
            )
            .await
        })
    });

    let st = state.clone();
    let reg = reg.with_fn(create_link_category_spec(), move |ctx: Ctx, args: Value| {
        let st = st.clone();
        Box::pin(async move { forward(&st, &ctx, "POST", "tracked-links/catalog", args).await })
    });

    let st = state.clone();
    let reg = reg.with_fn(
        list_automation_rules_spec(),
        move |ctx: Ctx, _args: Value| {
            let st = st.clone();
            Box::pin(async move { forward_get(&st, &ctx, "automation/rules").await })
        },
    );

    // kanban t_1064fdee (Card 19): the calendar dropdown an agent picks from — the account's own
    // calendars by NAME, each with the ID a rule saves.
    let st = state.clone();
    let reg = reg.with_fn(
        list_automation_calendar_options_spec(),
        move |ctx: Ctx, _args: Value| {
            let st = st.clone();
            Box::pin(async move { forward_get(&st, &ctx, "automation/calendar-options").await })
        },
    );

    let st = state.clone();
    let reg = reg.with_fn(
        create_automation_rule_spec(),
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { forward(&st, &ctx, "POST", "automation/rules", args).await })
        },
    );

    let st = state.clone();
    let reg = reg.with_fn(
        update_automation_rule_spec(),
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move {
                let id = id_arg(&args, "rule_id")?;
                let body = without(&args, "rule_id");
                forward(&st, &ctx, "PATCH", &format!("automation/rules/{id}"), body).await
            })
        },
    );

    let st = state.clone();
    let reg = reg.with_fn(
        list_automation_presets_spec(),
        move |ctx: Ctx, _args: Value| {
            let st = st.clone();
            Box::pin(async move { forward_get(&st, &ctx, "automation/presets").await })
        },
    );

    let st = state.clone();
    reg.with_fn(
        save_automation_preset_spec(),
        move |ctx: Ctx, args: Value| {
            let st = st.clone();
            Box::pin(async move { forward(&st, &ctx, "POST", "automation/presets", args).await })
        },
    )
}

fn list_automation_presets_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_automation_presets",
        "READ. The 12 automation types (New lead follow-up, Quote follow-up, Win-back, Appointment reminder, Payment reminder, Renewal reminder, New customer onboarding, After-sale follow-up, Review request, Referral request, Newsletter, Custom): what each starts on, sends, stops on, counts toward the message cap, its starter messages, plus this account's own saved presets.",
    )
    .schema(no_args())
    .min_role(Role::ReadOnly)
}

fn save_automation_preset_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_save_automation_preset",
        "WRITE. Save one of this account's OWN presets — visible only to this account. `based_on` is one of the preset types from coreswift_list_automation_presets; `settings` (optional) copies that preset when omitted. Every new automation needs `automation_type` (a preset type or `own:<id>`) when created through coreswift_create_automation_rule.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "based_on": { "type": "string" },
            "settings": { "type": "object" }
        },
        "required": ["name", "based_on"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

/// A non-empty string argument, trimmed. Refused in words when it is missing or blank.
fn required(args: &Value, name: &str) -> Result<String, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("{name} is required")))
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
            "{name} must be the uuid this account's list returns"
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
        "WRITE. Create (or re-save) a tracked link. `category` is the link type from this account's own catalogue (survey | offer | booking | content | download | outgoing | preference | custom, plus any custom type the account added — see coreswift_list_link_catalog) and pre-fills its default click tag when no tags are named. `tag_ids` names existing tags; `tag_names` finds-or-creates each tag by name and merges it with `tag_ids` (deduped by tag id — no second near-duplicate spelling is minted). For a `preference` link, `topic` becomes the `interest-<topic>` tag instead of typing the prefix. Naming ANY of `tag_ids`/`tag_names`/`topic` skips the category's default click tag. `automation_rule_id` optionally starts an automation on a real click (entered once per contact). `completion_tag_id` / `completion_after_clicks` are the clicked-vs-completed rule. Bot/scanner clicks never tag or start automations. The same destination updates the same row; unsubscribe links are never tracked.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "target_url": { "type": "string" },
            "label": { "type": "string" },
            "category": { "type": "string" },
            "link_kind": { "type": "string", "enum": ["interest", "visited", "offer", "custom"] },
            "tag_ids": { "type": "array", "items": { "type": "string" } },
            "tag_names": { "type": "array", "items": { "type": "string" }, "description": "Found-or-created by name; merges with tag_ids." },
            "topic": { "type": "string", "description": "preference links only: becomes the interest-<topic> tag." },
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
        "WRITE. Edit a tracked link's destination, label, type, tag set, start-automation or completion rule. An absent field is left alone. `tag_ids: []` with no `tag_names`/`topic` clears the tag set (the click is still counted); any of `tag_ids`/`tag_names`/`topic` present replaces the link's tag set with their merged, deduped result. `tag_names` finds-or-creates by name; for a `preference` link `topic` becomes the `interest-<topic>` tag. automation_rule_id/completion_tag_id \"\" or \"none\" clears them.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "link_id": { "type": "string" },
            "target_url": { "type": "string" },
            "label": { "type": "string" },
            "category": { "type": "string" },
            "link_kind": { "type": "string", "enum": ["interest", "visited", "offer", "custom"] },
            "tag_ids": { "type": "array", "items": { "type": "string" } },
            "tag_names": { "type": "array", "items": { "type": "string" }, "description": "Found-or-created by name; merges with tag_ids." },
            "topic": { "type": "string", "description": "preference links only: becomes the interest-<topic> tag." },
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

// ── link clicks + per-tenant catalogue ──────────────────────────────────────────────────────────

fn list_link_clicks_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_link_clicks",
        "READ. The people behind one tracked link's click count: each contact who clicked, their \
         click count, whether they completed it, and the total bot/scanner clicks filtered out.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "link_id": { "type": "string" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
        },
        "required": ["link_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn list_link_catalog_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_link_catalog",
        "READ. THIS workspace's own link-type catalogue (migration 332): each type's slug, label, \
         default click tag, completion tag, on/off state and whether it is a product default \
         (`is_system`) or a custom type this workspace added. Editing one workspace's catalogue \
         never affects another's.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "include_disabled": { "type": "boolean", "description": "Also list the switched-off types." }
        },
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

fn update_link_category_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_link_category",
        "WRITE. Edit ONE of this workspace's own link types — never the product template, so this \
         can never change another workspace. An absent field is left alone; `click_tag_name` / \
         `completion_tag_name` of \"\" clears it (the link type then only counts clicks). Naming a \
         new tag text creates it in this workspace (not a system tag) and its id comes back in the \
         response.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "slug": { "type": "string" },
            "is_enabled": { "type": "boolean" },
            "label": { "type": "string" },
            "click_tag_name": { "type": "string" },
            "completion_tag_name": { "type": "string" },
            "completion_after_clicks": { "type": "integer", "minimum": 0, "maximum": 100 }
        },
        "required": ["slug"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn create_link_category_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_link_category",
        "WRITE. Add a custom link type to this workspace's own catalogue (`is_system = false`). \
         `slug` defaults to a normalised form of `label`; an existing slug on this workspace is \
         refused instead of silently merged.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "label": { "type": "string" },
            "click_tag_name": { "type": "string" },
            "slug": { "type": "string" }
        },
        "required": ["label"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

// ── automation rules ────────────────────────────────────────────────────────────────────────────

fn list_automation_rules_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_automation_rules",
        "READ. Every automation rule on this workspace: its trigger, its action, whether it is \
         live, and its execution count.",
    )
    .schema(no_args())
    .min_role(Role::ReadOnly)
}

fn list_automation_calendar_options_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_automation_calendar_options",
        "READ. The calendar dropdown: every booking calendar on this workspace by NAME with the ID \
         an automation saves (active first, switched-off ones marked). Pass the `id` as \
         `action_config.calendar_id` (or `trigger_config.calendar_id` to fire on one calendar only) \
         to coreswift_create_automation_rule / coreswift_update_automation_rule — never a web \
         address, so a renamed calendar still sends the right link.",
    )
    .schema(no_args())
    .min_role(Role::ReadOnly)
}

/// The trigger/action vocabulary, documented here because this is the one place an agent can see
/// it before writing a rule — the handler's own validation is the enforcement (automation/handlers.rs).
const TRIGGER_TYPES_DOC: &str = "TagAdded ({{tag_id}}), TagRemoved, StageChanged, ScoreChanged, ListAdded, ListRemoved, LinkClicked ({{link_id}} optional, or {{}} for any tracked link), ContactCreated, date.renewal, contact.inactive, email.opened, EmailReplied, TextReplied, AppointmentBooked, PurchaseMade ({{service}} or {{product_slug}} or {{product_id}} optional, or {{}} for any purchase), QuoteSent, QuoteViewed, QuoteAccepted, QuoteDeclined, QuoteExpired, QuoteNotAccepted (not accepted after {{days}} days), EsignSent, EsignSigned, EsignDeclined, EsignNotSigned (not signed after the number of days chosen on the document), InvoiceSent, InvoicePaid, InvoicePartlyPaid, InvoiceOverdue (overdue by {{days}} days past the due date), CouponApplied ({{code}} optional, or {{}} for any code), CouponRedeemed ({{code}} optional, or {{}} for any code), BumpAccepted ({{offer_id}} optional, or {{}} for any offer), UpsellAccepted ({{offer_id}} optional, or {{}} for any offer), UpsellDeclined ({{offer_id}} optional, or {{}} for any offer), JobDone, BookingRescheduled ({{calendar_id}} optional), BookingCanceled ({{calendar_id}} optional), BookingNoShow ({{calendar_id}} optional), BookingCompleted ({{calendar_id}} optional) — AppointmentBooked and the four Booking* triggers accept trigger_config.calendar_id to fire on ONE calendar only";
const ACTION_TYPES_DOC: &str = "AddTag ({{tag_id}}), RemoveTag ({{tag_id}}), MovePipeline, AddToList, RemoveFromList, Webhook, NotifyUser, CreateTask, StartAutomation ({{rule_id}}), StopAutomation ({{rule_id}}), SendCalendarLink ({{calendar_id}} from coreswift_list_automation_calendar_options, optional channel email|sms, optional template_id) — sends the booking link for that calendar, resolved at send time; a calendar that is switched off or deleted parks the rule instead of mailing a dead link";

fn create_automation_rule_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_create_automation_rule",
        &format!(
            "WRITE. Create an automation rule. `automation_type` is REQUIRED and is one of the preset \
             keys from coreswift_list_automation_presets (or `own:<id>` for this account's own preset). \
             Choosing it fills every unset setting (starts-when, message sequence, stop rules, sending \
             hours, message cap) from that preset. `trigger_type` is one of: {TRIGGER_TYPES_DOC}. \
             `action_type` is one of: {ACTION_TYPES_DOC}. `is_active: false` saves it as a draft — it \
             exists but never fires."
        ),
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "automation_type": { "type": "string" },
            "trigger_type": { "type": "string" },
            "trigger_config": { "type": "object" },
            "action_type": { "type": "string" },
            "action_config": { "type": "object" },
            "steps": { "type": "array" },
            "sending_hours": { "type": "object" },
            "counts_toward_cap": { "type": "boolean" },
            "stop_rules": { "type": "array" },
            "is_active": { "type": "boolean" }
        },
        "required": ["name", "automation_type"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

fn update_automation_rule_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_automation_rule",
        &format!(
            "WRITE. Edit an automation rule in place. An absent field is left alone. \
             `trigger_type` is one of: {TRIGGER_TYPES_DOC}. `action_type` is one of: \
             {ACTION_TYPES_DOC}. Pausing (`is_active: false`) also cancels every queued step this \
             rule still had waiting — nothing fires late."
        ),
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "rule_id": { "type": "string" },
            "name": { "type": "string" },
            "description": { "type": "string" },
            "trigger_type": { "type": "string" },
            "trigger_config": { "type": "object" },
            "action_type": { "type": "string" },
            "action_config": { "type": "object" },
            "is_active": { "type": "boolean" }
        },
        "required": ["rule_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}
