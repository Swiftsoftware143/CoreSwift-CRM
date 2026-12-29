//! MCP server (streamable HTTP, JSON responses) at `POST /mcp`, so agents (Claude, Hermes,
//! Agent Hub agents) can read availability and book on an account's calendars.
//!
//! Auth: the same account API keys as `/v1` (`Authorization: Bearer cswk_...`). Each tool needs a
//! scope: `read` for looking, `book` for creating, moving and cancelling. `tools/list` only shows
//! the tools the key may use.

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AppState, api_key_scoped, key_calendar};
use crate::engine::{AvailabilityQuery, BookRequest, RescheduleRequest};
use crate::error::{CalError, Result};
use crate::model::{Actor, ApiKey, Scope};
use crate::time::Interval;

pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

pub fn routes() -> Router<AppState> {
    Router::new().route("/mcp", post(handle).get(no_stream).delete(end_session))
}

/// This server answers every request with JSON and has no server-to-client stream.
async fn no_stream() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        "use POST",
    )
        .into_response()
}

async fn end_session() -> StatusCode {
    StatusCode::NO_CONTENT
}

struct ToolDef {
    name: &'static str,
    scope: Scope,
    description: &'static str,
    schema: fn() -> Value,
}

fn location_schema() -> Value {
    json!({
        "type": "object",
        "description": "Customer's address. Needed when the calendar routes jobs by service area (zip at least).",
        "properties": {
            "address": { "type": "string" }, "zip": { "type": "string" }, "state": { "type": "string", "description": "Two-letter code, e.g. FL" },
            "county": { "type": "string" }, "lat": { "type": "number" }, "lon": { "type": "number" }
        }
    })
}

fn customer_schema() -> Value {
    json!({ "type": "object", "properties": { "name": { "type": "string" }, "email": { "type": "string" }, "phone": { "type": "string" } } })
}

fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "list_calendars",
            scope: Scope::Read,
            description: "List this account's calendars with their type (appointment, inventory = ad/capacity slots, date_range) and time zone.",
            schema: || json!({ "type": "object", "properties": {} }),
        },
        ToolDef {
            name: "get_calendar",
            scope: Scope::Read,
            description: "What a booking on this calendar needs: its services (length, price), whether an address is required, staff a customer may pick, repeat options and seat limits.",
            schema: || json!({ "type": "object", "required": ["calendar_id"], "properties": { "calendar_id": { "type": "string" } } }),
        },
        ToolDef {
            name: "get_availability",
            scope: Scope::Read,
            description: "Open times (appointment), open dates (date_range) or open slots (inventory). Send the customer's location when get_calendar says location_required; coverage 'no_coverage' with request_only true means booking will create a dispatch request instead.",
            schema: || {
                json!({
                    "type": "object", "required": ["calendar_id"],
                    "properties": {
                        "calendar_id": { "type": "string" },
                        "from": { "type": "string", "format": "date-time" }, "to": { "type": "string", "format": "date-time" },
                        "days": { "type": "integer", "minimum": 1, "maximum": 62, "description": "Default 14" },
                        "service_id": { "type": "string" }, "staff_id": { "type": "string" },
                        "seats": { "type": "integer", "minimum": 1 },
                        "tz": { "type": "string", "description": "Show times in this zone, e.g. America/Chicago" },
                        "location": location_schema()
                    }
                })
            },
        },
        ToolDef {
            name: "create_booking",
            scope: Scope::Book,
            description: "Book. Appointment needs starts_at; inventory needs slot_id (and seats); date_range needs start_date and end_date. Add recurrence for a repeating visit. The CRM contact is matched or created and the account's automations run. Use idempotency_key so a retry never books twice. This makes a real booking: confirm the details with the person first.",
            schema: || {
                json!({
                    "type": "object", "required": ["calendar_id"],
                    "properties": {
                        "calendar_id": { "type": "string" },
                        "starts_at": { "type": "string", "format": "date-time" },
                        "slot_id": { "type": "string" }, "seats": { "type": "integer", "minimum": 1 },
                        "attendees": { "type": "array", "items": { "type": "string" } },
                        "start_date": { "type": "string", "format": "date" }, "end_date": { "type": "string", "format": "date" },
                        "service_id": { "type": "string" }, "staff_id": { "type": "string" },
                        "customer": customer_schema(), "location": location_schema(),
                        "notes": { "type": "string" }, "tz": { "type": "string" },
                        "idempotency_key": { "type": "string" },
                        "recurrence": {
                            "type": "object", "required": ["frequency"],
                            "properties": {
                                "frequency": { "type": "string", "enum": ["weekly", "monthly_date", "monthly_weekday"] },
                                "every": { "type": "integer", "minimum": 1 }, "count": { "type": "integer", "minimum": 1 },
                                "until": { "type": "string", "format": "date" }
                            }
                        }
                    }
                })
            },
        },
        ToolDef {
            name: "get_booking",
            scope: Scope::Read,
            description: "One booking by id.",
            schema: || json!({ "type": "object", "required": ["booking_id"], "properties": { "booking_id": { "type": "string" } } }),
        },
        ToolDef {
            name: "list_bookings",
            scope: Scope::Read,
            description: "Bookings on a calendar between from and to (default: the next 14 days).",
            schema: || {
                json!({
                    "type": "object", "required": ["calendar_id"],
                    "properties": {
                        "calendar_id": { "type": "string" },
                        "from": { "type": "string", "format": "date-time" }, "to": { "type": "string", "format": "date-time" },
                        "include_cancelled": { "type": "boolean" }
                    }
                })
            },
        },
        ToolDef {
            name: "reschedule_booking",
            scope: Scope::Book,
            description: "Move a booking: starts_at (appointment), start_date and end_date (date_range) or slot_id (inventory). The customer is affected: confirm with the person first.",
            schema: || {
                json!({
                    "type": "object", "required": ["booking_id"],
                    "properties": {
                        "booking_id": { "type": "string" }, "starts_at": { "type": "string", "format": "date-time" },
                        "start_date": { "type": "string", "format": "date" }, "end_date": { "type": "string", "format": "date" },
                        "slot_id": { "type": "string" }
                    }
                })
            },
        },
        ToolDef {
            name: "cancel_booking",
            scope: Scope::Book,
            description: "Cancel a booking and free its time. The customer is affected: confirm with the person first.",
            schema: || json!({ "type": "object", "required": ["booking_id"], "properties": { "booking_id": { "type": "string" } } }),
        },
    ]
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

pub fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "coreswift-calendar", "title": "CoreSwift Calendar", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Book on this CoreSwift account's calendars. Call get_calendar first to see what a booking needs, then get_availability, then create_booking. Booking, moving and cancelling affect real customers: confirm the details with the person before calling them."
    })
}

fn tool_text(v: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&v).unwrap_or_default();
    let mut out = json!({ "content": [ { "type": "text", "text": text } ], "isError": is_error });
    if !is_error {
        out["structuredContent"] = v;
    }
    out
}

#[derive(Deserialize)]
struct Id {
    calendar_id: Option<String>,
    booking_id: Option<String>,
}

fn need<'a>(v: &'a Option<String>, name: &str) -> Result<&'a str> {
    v.as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CalError::bad(format!("{name} is required")))
}

fn parse<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T> {
    serde_json::from_value(args.clone())
        .map_err(|e| CalError::bad(format!("invalid arguments: {e}")))
}

async fn run_tool(e: &AppState, key: &ApiKey, name: &str, args: &Value) -> Result<Value> {
    let ids: Id = parse(args)?;
    let actor = Actor::ApiKey { key_id: key.id };
    match name {
        "list_calendars" => {
            let cals = e.host.list_calendars(&key.tenant_id).await?;
            Ok(
                json!({ "calendars": cals.iter().map(|c| json!({ "id": c.id, "name": c.name, "kind": c.kind, "timezone": c.tz.name() })).collect::<Vec<_>>() }),
            )
        }
        "get_calendar" => {
            let cal = key_calendar(e, key, need(&ids.calendar_id, "calendar_id")?).await?;
            super::public::setup(e, &cal).await
        }
        "get_availability" => {
            let cal_id = need(&ids.calendar_id, "calendar_id")?.to_string();
            key_calendar(e, key, &cal_id).await?;
            let mut q: AvailabilityQuery = parse(args)?;
            if q.location.is_none() {
                // Also accept zip/state/... at the top level.
                let flat: super::public::AvailabilityParams = parse(args)?;
                q.location = AvailabilityQuery::from(flat).location;
            }
            let mut a = serde_json::to_value(e.availability(&cal_id, q, &actor).await?)
                .map_err(CalError::store)?;
            for list in ["times", "dates", "slots"] {
                if let Some(arr) = a.get_mut(list).and_then(Value::as_array_mut)
                    && arr.len() > 100 {
                        let more = arr.len() - 100;
                        arr.truncate(100);
                        a["note"] =
                            json!(format!("{more} more not shown; narrow from/to to see them"));
                    }
            }
            Ok(a)
        }
        "create_booking" => {
            let cal_id = need(&ids.calendar_id, "calendar_id")?.to_string();
            key_calendar(e, key, &cal_id).await?;
            let mut req: BookRequest = parse(args)?;
            req.idempotency_key = req
                .idempotency_key
                .take()
                .map(|k| format!("mcp:{}:{k}", key.id));
            e.book_idempotent(&cal_id, req, &actor).await
        }
        "get_booking" | "reschedule_booking" | "cancel_booking" => {
            let id = need(&ids.booking_id, "booking_id")?;
            let rec = e.booking(id).await?;
            if rec.tenant_id != key.tenant_id {
                return Err(CalError::not_found("booking not found"));
            }
            match name {
                "get_booking" => serde_json::to_value(rec).map_err(CalError::store),
                "reschedule_booking" => {
                    let r: RescheduleRequest = parse(args)?;
                    serde_json::to_value(e.reschedule(id, r, &actor).await?)
                        .map_err(CalError::store)
                }
                _ => serde_json::to_value(e.cancel(id).await?).map_err(CalError::store),
            }
        }
        "list_bookings" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct W {
                from: Option<DateTime<Utc>>,
                to: Option<DateTime<Utc>>,
                include_cancelled: bool,
            }
            let w: W = parse(args)?;
            let cal_id = need(&ids.calendar_id, "calendar_id")?;
            key_calendar(e, key, cal_id).await?;
            let from = w.from.unwrap_or_else(|| e.host.now());
            let to = w.to.unwrap_or(from + Duration::days(14));
            if to <= from || to - from > Duration::days(366) {
                return Err(CalError::bad("to must be after from, within a year"));
            }
            let mut list = e
                .store
                .bookings_for_calendar(cal_id, Interval::new(from, to))
                .await?;
            if !w.include_cancelled {
                list.retain(|b| b.status == crate::model::BookingStatus::Booked);
            }
            list.sort_by_key(|b| (b.starts_at, b.start_date));
            list.truncate(200);
            Ok(json!({ "bookings": list }))
        }
        _ => Err(CalError::not_found(format!("unknown tool {name}"))),
    }
}

async fn handle_one(e: &AppState, key: &ApiKey, msg: Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(rpc_error(Value::Null, -32600, "invalid request"));
    };
    let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = obj.get("id").cloned() else {
        // A notification (notifications/initialized, notifications/cancelled, ...): no answer.
        return None;
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => rpc_result(id, initialize_result(&params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => {
            let list: Vec<Value> = tools()
                .into_iter()
                .filter(|t| key.scopes.contains(&t.scope))
                .map(|t| {
                    json!({
                        "name": t.name, "description": t.description, "inputSchema": (t.schema)(),
                        "annotations": {
                            "readOnlyHint": t.scope == Scope::Read,
                            "destructiveHint": t.name == "cancel_booking",
                            "idempotentHint": t.scope == Scope::Read,
                            "openWorldHint": false
                        }
                    })
                })
                .collect();
            rpc_result(id, json!({ "tools": list }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let Some(def) = tools().into_iter().find(|t| t.name == name) else {
                return Some(rpc_error(id, -32602, &format!("unknown tool {name}")));
            };
            if !key.scopes.contains(&def.scope) {
                let scope = if def.scope == Scope::Book {
                    "book"
                } else {
                    "read"
                };
                return Some(rpc_result(
                    id,
                    tool_text(
                        json!({ "error": format!("this API key doesn't have the {scope} scope") }),
                        true,
                    ),
                ));
            }
            match run_tool(e, key, name, &args).await {
                Ok(v) => rpc_result(id, tool_text(v, false)),
                Err(err) => {
                    let msg = match &err {
                        CalError::Host(x) | CalError::Store(x) => {
                            tracing::error!(error = %x, tool = name, "MCP tool failed");
                            "something went wrong, please try again".to_string()
                        }
                        other => other.to_string(),
                    };
                    rpc_result(
                        id,
                        tool_text(json!({ "error": msg, "code": err.code() }), true),
                    )
                }
            }
        }
        "resources/list" => rpc_result(id, json!({ "resources": [] })),
        "prompts/list" => rpc_result(id, json!({ "prompts": [] })),
        _ => rpc_error(id, -32601, &format!("method not found: {method}")),
    })
}

async fn handle(State(e): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if !e.features.mcp {
        return CalError::FeatureOff("MCP").into_response();
    }
    let key = match api_key_scoped(&e, &headers, None).await {
        Ok(k) => k,
        Err(err) => {
            let mut r = err.into_response();
            r.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            return r;
        }
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return Json(rpc_error(Value::Null, -32700, "parse error")).into_response(),
    };
    let is_init = |m: &Value| m.get("method").and_then(Value::as_str) == Some("initialize");
    let init = match &msg {
        Value::Array(a) => a.iter().any(is_init),
        m => is_init(m),
    };
    let answer = match msg {
        Value::Array(batch) => {
            if batch.is_empty() {
                Some(rpc_error(Value::Null, -32600, "empty batch"))
            } else {
                let mut out = vec![];
                for m in batch {
                    if let Some(r) = handle_one(&e, &key, m).await {
                        out.push(r);
                    }
                }
                (!out.is_empty()).then_some(Value::Array(out))
            }
        }
        m => handle_one(&e, &key, m).await,
    };
    match answer {
        None => StatusCode::ACCEPTED.into_response(),
        Some(v) => {
            let mut r = Json(v).into_response();
            if init
                && let Ok(h) = HeaderValue::from_str(&Uuid::new_v4().to_string()) {
                    r.headers_mut().insert("mcp-session-id", h);
                }
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_protocol_version() {
        assert_eq!(
            initialize_result(&json!({"protocolVersion": "2025-11-25"}))["protocolVersion"],
            "2025-11-25"
        );
        assert_eq!(
            initialize_result(&json!({"protocolVersion": "2024-11-05"}))["protocolVersion"],
            DEFAULT_PROTOCOL_VERSION
        );
        assert_eq!(
            initialize_result(&Value::Null)["protocolVersion"],
            DEFAULT_PROTOCOL_VERSION
        );
    }

    #[test]
    fn every_tool_has_an_object_schema() {
        let t = tools();
        assert_eq!(t.len(), 8);
        for d in t {
            assert_eq!((d.schema)()["type"], "object", "{}", d.name);
        }
    }
}
