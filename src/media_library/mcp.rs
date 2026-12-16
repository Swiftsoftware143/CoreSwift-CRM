//! The media library as NAMED MCP tools.
//!
//! Every tool forwards to the console's own handler through `/api` re-issue, so validation,
//! tenancy and the admin role check stay the handler's — no second copy of the logic here.
//! `coreswift_delete_media_asset` is registered ONLY on a door whose credential may delete.

use mcp_door::{Ctx, Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Map, Value};

use crate::mcp_door::{forward, forward_destructive, forward_get};
use crate::AppState;

pub const MEDIA_TOOL_NAMES: [&str; 7] = [
    "coreswift_list_media_assets",
    "coreswift_get_media_asset",
    "coreswift_upload_media_asset",
    "coreswift_update_media_asset",
    "coreswift_replace_media_asset",
    "coreswift_use_media_asset",
    "coreswift_delete_media_asset",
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
    let reg = add_tool!(reg, state, update_spec(), update);
    let reg = add_tool!(reg, state, replace_spec(), replace);
    let reg = add_tool!(reg, state, use_spec(), use_as);
    if allow_delete {
        add_tool!(reg, state, delete_spec(), delete)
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

fn picked(args: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(obj) = args.as_object() {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                if !v.is_null() {
                    out.insert((*key).to_string(), v.clone());
                }
            }
        }
    }
    out
}

fn list_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_list_media_assets",
        "READ. This workspace's media library: the logos, email images and avatars stored once \
         per account, with each image's stable public link and whether it is published. Also \
         says which image is the account logo and which is the profile picture.",
    )
    .schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
    .min_role(Role::ReadOnly)
}

async fn list(st: &AppState, ctx: &Ctx, _args: &Value) -> Result<Value, ToolError> {
    forward_get(st, ctx, "media-library/assets").await
}

fn get_spec() -> ToolSpec {
    ToolSpec::read(
        "coreswift_get_media_asset",
        "READ. One image in this workspace's media library by its id.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"asset_id": {"type": "string", "description": "The image id from list_media_assets."}},
        "required": ["asset_id"],
        "additionalProperties": false
    }))
    .min_role(Role::ReadOnly)
}

async fn get(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = required(args, "asset_id")?;
    forward_get(st, ctx, &format!("media-library/assets/{id}")).await
}

fn upload_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_upload_media_asset",
        "WRITE. Upload one account image (PNG, JPEG, GIF or WebP, up to about 1.4 MB) as \
         base64. purpose is logo, email_image, avatar or general. Set is_published true when \
         the stable public link should work on public pages and in email; false keeps it a \
         draft only this workspace can read. Stored ONCE per account — replace the image in \
         place later and every surface that uses its link updates.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "description": "A short name unique in this workspace."},
            "purpose": {"type": "string", "enum": ["logo", "email_image", "avatar", "general"]},
            "is_published": {"type": "boolean", "description": "true = public link works; false = draft."},
            "data_base64": {"type": "string", "description": "The image bytes as standard base64 (a data: URL is accepted)."}
        },
        "required": ["name", "data_base64"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn upload(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let fields = picked(args, &["name", "purpose", "is_published", "data_base64"]);
    forward(
        st,
        ctx,
        "POST",
        "media-library/assets",
        Value::Object(fields),
    )
    .await
}

fn update_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_update_media_asset",
        "WRITE. Rename an image, change its purpose, or publish/unpublish it. Renaming or \
         unpublishing never changes the public link; replacing the bytes uses \
         coreswift_replace_media_asset.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "asset_id": {"type": "string"},
            "name": {"type": "string"},
            "purpose": {"type": "string", "enum": ["logo", "email_image", "avatar", "general"]},
            "is_published": {"type": "boolean"}
        },
        "required": ["asset_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn update(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = required(args, "asset_id")?;
    let fields = picked(args, &["name", "purpose", "is_published"]);
    forward(
        st,
        ctx,
        "PATCH",
        &format!("media-library/assets/{id}"),
        Value::Object(fields),
    )
    .await
}

fn replace_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_replace_media_asset",
        "WRITE. Replace an image's bytes IN PLACE (base64 PNG/JPEG/GIF/WebP). The id and public \
         link stay the same, so every page, email and avatar already pointing at it shows the \
         new picture with no edit on each item.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "asset_id": {"type": "string"},
            "data_base64": {"type": "string", "description": "The new image bytes as standard base64."}
        },
        "required": ["asset_id", "data_base64"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn replace(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = required(args, "asset_id")?;
    let data = required(args, "data_base64")?;
    forward(
        st,
        ctx,
        "PUT",
        &format!("media-library/assets/{id}/content"),
        json!({"data_base64": data}),
    )
    .await
}

fn use_spec() -> ToolSpec {
    ToolSpec::write(
        "coreswift_use_media_asset",
        "WRITE. Point a surface at a PUBLISHED image: branding_logo sets the account logo, \
         avatar sets the caller's profile picture, email_image just returns the link to embed \
         in email templates. Replacing the image later updates every surface.",
    )
    .schema(json!({
        "type": "object",
        "properties": {
            "asset_id": {"type": "string"},
            "surface": {"type": "string", "enum": ["branding_logo", "avatar", "email_image"]}
        },
        "required": ["asset_id", "surface"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn use_as(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = required(args, "asset_id")?;
    let surface = required(args, "surface")?;
    forward(
        st,
        ctx,
        "POST",
        &format!("media-library/assets/{id}/use"),
        json!({"surface": surface}),
    )
    .await
}

fn delete_spec() -> ToolSpec {
    ToolSpec::destructive(
        "coreswift_delete_media_asset",
        "DELETE. Remove one image from this workspace's media library and clear any logo or \
         avatar pointer that used its link.",
    )
    .schema(json!({
        "type": "object",
        "properties": {"asset_id": {"type": "string"}},
        "required": ["asset_id"],
        "additionalProperties": false
    }))
    .min_role(Role::Workspace)
}

async fn delete(st: &AppState, ctx: &Ctx, args: &Value) -> Result<Value, ToolError> {
    let id = required(args, "asset_id")?;
    forward_destructive(
        st,
        ctx,
        "DELETE",
        &format!("media-library/assets/{id}"),
        json!({}),
    )
    .await
}
