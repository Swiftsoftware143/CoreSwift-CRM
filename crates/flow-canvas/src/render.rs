//! Merge fields in message text and value lookups for conditions.
//!
//! Run-time merge fields use `{{ ... }}`:
//!   {{first_name}}  {{first_name|there}} (fallback)  {{contact.city}}
//!   {{event.answers.service}}  {{var.incentive_link}}  {{incentive_link}}
//!   {{calendar_link:CALENDAR_ID}}
//! Template-time placeholders use `[[ ... ]]` and are filled when a template is applied.

use serde_json::Value;
use std::collections::HashMap;

use crate::host::Contact;

fn path<'a>(mut v: &'a Value, parts: &[&str]) -> Option<&'a Value> {
    for p in parts {
        v = match v {
            Value::Object(m) => m.get(*p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(v)
}

fn contact_value(contact: &Contact, key: &str) -> Option<Value> {
    let s = |o: &Option<String>| o.clone().map(Value::String);
    match key {
        "id" => Some(Value::String(contact.id.clone())),
        "first_name" => s(&contact.first_name),
        "last_name" => s(&contact.last_name),
        "name" | "full_name" => {
            let n = [contact.first_name.clone(), contact.last_name.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
            if n.is_empty() {
                None
            } else {
                Some(Value::String(n))
            }
        }
        "email" => s(&contact.email),
        "phone" => s(&contact.phone),
        "score" => contact.score.and_then(|f| serde_json::Number::from_f64(f).map(Value::Number)),
        "score_band" => s(&contact.score_band),
        "owner" | "owner_id" => s(&contact.owner_id),
        "timezone" => s(&contact.timezone),
        "tags" => Some(Value::Array(contact.tags.iter().cloned().map(Value::String).collect())),
        _ => {
            let parts: Vec<&str> = key.split('.').collect();
            let first = contact.fields.get(parts[0])?;
            path(first, &parts[1..]).cloned()
        }
    }
}

/// Resolves "event.x", "var.x", "contact.x" or a bare contact field name.
pub fn resolve(value_ref: &str, contact: &Contact, context: &Value) -> Option<Value> {
    let r = value_ref.trim();
    if let Some(rest) = r.strip_prefix("event.") {
        let parts: Vec<&str> = rest.split('.').collect();
        return context.get("event").and_then(|e| path(e, &parts)).cloned();
    }
    if let Some(rest) = r.strip_prefix("var.") {
        let parts: Vec<&str> = rest.split('.').collect();
        return context.get("vars").and_then(|e| path(e, &parts)).cloned();
    }
    if let Some(rest) = r.strip_prefix("contact.") {
        return contact_value(contact, rest);
    }
    contact_value(contact, r)
}

pub fn as_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(as_text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

pub fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', "").parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Splits text into literal parts and `{{token}}` parts.
fn scan(text: &str, mut on_token: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                out.push_str(&on_token(after[..end].trim()));
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Calendar ids named in `{{calendar_link:ID}}` tokens, so the executor can fetch them first.
pub fn calendar_ids(text: &str) -> Vec<String> {
    let mut ids = vec![];
    scan(text, |t| {
        if let Some(id) = t.strip_prefix("calendar_link:") {
            ids.push(id.trim().to_string());
        }
        String::new()
    });
    ids.sort();
    ids.dedup();
    ids
}

/// Replaces every merge field with a harmless word, for checking the JSON shape of a body.
pub fn strip_merges(text: &str) -> String {
    scan(text, |_| "x".to_string())
}

/// Fills merge fields. Unknown fields become empty (or their fallback).
pub fn render(text: &str, contact: &Contact, context: &Value, calendar_links: &HashMap<String, String>) -> String {
    scan(text, |token| {
        let (key, fallback) = match token.split_once('|') {
            Some((k, f)) => (k.trim(), f.trim().to_string()),
            None => (token, String::new()),
        };
        if let Some(id) = key.strip_prefix("calendar_link:") {
            return calendar_links.get(id.trim()).cloned().unwrap_or(fallback);
        }
        let value = if key.contains('.') {
            resolve(key, contact, context)
        } else {
            // Bare names: contact first, then a variable of that name (e.g. incentive_link).
            resolve(key, contact, context).or_else(|| resolve(&format!("var.{key}"), contact, context))
        };
        match value.map(|v| as_text(&v)) {
            Some(s) if !s.is_empty() => s,
            _ => fallback,
        }
    })
}

/// JSON-safe rendering for webhook bodies: each value is escaped as a JSON string body.
pub fn render_json(text: &str, contact: &Contact, context: &Value, calendar_links: &HashMap<String, String>) -> String {
    scan(text, |token| {
        let single = format!("{{{{{token}}}}}");
        let s = render(&single, contact, context, calendar_links);
        let quoted = serde_json::to_string(&s).unwrap_or_default();
        quoted[1..quoted.len() - 1].to_string()
    })
}

/// Fills `[[key]]` template placeholders from answers.
pub fn fill_placeholders(text: &str, answers: &serde_json::Map<String, Value>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("]]") {
            Some(end) => {
                let key = after[..end].trim();
                out.push_str(&answers.get(key).map(as_text).unwrap_or_default());
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}
