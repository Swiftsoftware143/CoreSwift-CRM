//! MILESTONE PLAYBOOKS — the `coreswift-playbooks` v1 format (David, 31 Dec 2026).
//!
//! This is the SECOND format the library carries, beside the v5 catalogue. It lives in
//! `coreswift-milestone-playbooks.json` (embedded with `include_str!`, so it ships in the binary and
//! a deploy can never lose it). One file carries:
//!
//!   * 13 playbooks (`first-30-days` … `message-preferences`) — each with `starts`, `stops`,
//!     `report`, `check_first`, `settings` and messages that carry a CHANNEL (Email / Text / Task /
//!     Draft / Action), an AUDIENCE (`contact` / `owner` / `manager` / `system`), a `delay_minutes`
//!     (negative = before the date), an optional `condition` and their own `id`;
//!   * 7 new automation types (`Reorder reminder`, `Usage drop check-in`, …) with their group, the
//!     cap flag and `sending: false`;
//!   * 43 field names and 10 rules (the vocabulary the console shows and the install enforces).
//!
//! `{business}`, `{service}`, `{link}`, `{sender}` come from the account's saved answers. `[square
//! brackets]` are filled per contact, deal, ticket or playbook when sending — and a blank one HOLDS
//! that message (except the three gift/offer/reward fields, whose whole line is removed).
//!
//! This file is DATA + VALIDATION only. Installing is `service::install_milestone`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

/// The embedded definition. `FORBIDDEN: do not edit the JSON without bumping its version.`
pub const MILESTONE_JSON: &str = include_str!("coreswift-milestone-playbooks.json");

pub const FORMAT: &str = "coreswift-playbooks";
pub const VERSION: i32 = 1;

/// The 14 condition keys a message may carry (v1).
pub const CONDITIONS: &[&str] = &[
    "setup_not_finished",
    "not_ordered",
    "no_decision",
    "not_recovered",
    "still_stalled",
    "not_contacted",
    "not_kept_open",
    "not_rated",
    "rating_low",
    "not_clicked",
    "joined",
    "preferences_changed",
    "quiet_180",
    "quiet_180_no_answer",
];

/// The five message channels.
pub const CHANNELS: &[&str] = &["Email", "Text", "Task", "Draft", "Action"];

/// Who a message is for.
pub const AUDIENCES: &[&str] = &["contact", "owner", "manager", "system"];

/// The account-level answer tokens that may appear in `{braces}`.
pub const ANSWER_TOKENS: &[&str] = &["business", "service", "link", "sender"];

/// The three fields that may be left blank — their whole line is removed, never held.
pub const OPTIONAL_BLANK_FIELDS: &[&str] = &[
    "Thank-you gift",
    "Comeback offer",
    "Referral reward details",
];

/// The 7 NEW automation types and the preset key each one seeds into the engine as.
pub const NEW_AUTOMATION_TYPE_KEYS: &[(&str, &str)] = &[
    ("Reorder reminder", "reorder-reminder"),
    ("Usage drop check-in", "usage-drop-checkin"),
    ("Stalled deal alert", "stalled-deal-alert"),
    ("Hot lead routing", "hot-lead-routing"),
    ("Ticket rating", "ticket-rating"),
    ("Customer milestone", "customer-milestone"),
    ("Message preferences", "message-preferences"),
];

/// The 4 v1 `types` that name an automation type that already exists in the v5 preset list.
pub const EXISTING_TYPE_KEYS: &[(&str, &str)] = &[
    ("New customer onboarding", "new-customer-onboarding"),
    ("Renewal reminder", "renewal-reminder"),
    ("Quote follow-up", "quote-follow-up"),
    ("Win-back", "win-back"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneMsg {
    pub channel: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub delay_minutes: i64,
    #[serde(rename = "when", default)]
    pub when_text: String,
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestonePlaybook {
    pub id: String,
    #[serde(default = "one")]
    pub version: i32,
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub industry: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub starts: String,
    #[serde(default)]
    pub stops: String,
    #[serde(default)]
    pub report: String,
    #[serde(default)]
    pub check_first: String,
    #[serde(default)]
    pub settings: Value,
    #[serde(default)]
    pub messages: Vec<MilestoneMsg>,
}

fn one() -> i32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationType {
    pub name: String,
    #[serde(default, rename = "new")]
    pub is_new: bool,
    #[serde(default)]
    pub starts: String,
    #[serde(default)]
    pub sends: String,
    #[serde(default)]
    pub stops: String,
    #[serde(default)]
    pub cap: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub sending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneFile {
    pub format: String,
    #[serde(default)]
    pub version: i32,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub automation_types: Vec<AutomationType>,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub playbooks: Vec<MilestonePlaybook>,
}

static FILE: std::sync::OnceLock<MilestoneFile> = std::sync::OnceLock::new();

/// The parsed embedded definition. Panics only if the shipped JSON were corrupt — the unit test
/// `embedded_file_is_valid` fails first in CI.
pub fn file() -> &'static MilestoneFile {
    FILE.get_or_init(|| {
        parse(MILESTONE_JSON)
            .unwrap_or_else(|e| panic!("coreswift-milestone-playbooks.json is invalid: {e}"))
    })
}

pub fn parse(raw: &str) -> Result<MilestoneFile, String> {
    let f: MilestoneFile = serde_json::from_str(raw).map_err(|e| format!("not valid JSON: {e}"))?;
    let errs = validate(&f);
    if errs.is_empty() {
        Ok(f)
    } else {
        Err(errs.join("; "))
    }
}

/// Validate the whole definition against the v1 vocabulary. Every failure is a sentence.
pub fn validate(f: &MilestoneFile) -> Vec<String> {
    let mut e: Vec<String> = Vec::new();
    if f.format != FORMAT {
        e.push(format!(
            "format must be \"{FORMAT}\", found \"{}\"",
            f.format
        ));
    }
    if f.version != VERSION {
        e.push(format!("version must be {VERSION}, found {}", f.version));
    }
    if f.playbooks.len() != 13 {
        e.push(format!(
            "expected 13 playbooks, found {}",
            f.playbooks.len()
        ));
    }
    if f.automation_types.len() != 7 {
        e.push(format!(
            "expected 7 automation types, found {}",
            f.automation_types.len()
        ));
    }
    if f.fields.len() != 43 {
        e.push(format!("expected 43 fields, found {}", f.fields.len()));
    }
    if f.rules.len() != 10 {
        e.push(format!("expected 10 rules, found {}", f.rules.len()));
    }
    let field_set: std::collections::HashSet<&str> = f.fields.iter().map(String::as_str).collect();
    let mut ids = std::collections::HashSet::new();
    for p in &f.playbooks {
        if p.id.trim().is_empty() || !ids.insert(p.id.clone()) {
            e.push(format!("playbook id \"{}\" is empty or repeated", p.id));
        }
        if p.messages.is_empty() {
            e.push(format!("playbook \"{}\" has no messages", p.id));
        }
        let mut mids = std::collections::HashSet::new();
        for m in &p.messages {
            if !CHANNELS.contains(&m.channel.as_str()) {
                e.push(format!("{}: unknown channel \"{}\"", p.id, m.channel));
            }
            if !AUDIENCES.contains(&m.to.as_str()) {
                e.push(format!("{}: unknown audience \"{}\"", p.id, m.to));
            }
            if let Some(c) = m.condition.as_deref() {
                if !CONDITIONS.contains(&c) {
                    e.push(format!("{}: unknown condition \"{c}\"", p.id));
                }
            }
            if m.id.trim().is_empty() || !mids.insert(m.id.clone()) {
                e.push(format!(
                    "{}: message id \"{}\" is empty or repeated",
                    p.id, m.id
                ));
            }
            for text in [m.subject.as_str(), m.body.as_str()] {
                for tok in brace_tokens(text) {
                    if !ANSWER_TOKENS.contains(&tok.as_str()) {
                        e.push(format!("{}: unknown {{{tok}}} in message {}", p.id, m.id));
                    }
                }
                for field in bracket_tokens(text) {
                    if !field_set.contains(field.as_str()) {
                        e.push(format!(
                            "{}: [{}] in message {} is not one of the 43 fields",
                            p.id, field, m.id
                        ));
                    }
                }
            }
        }
    }
    for t in &f.automation_types {
        if t.name.trim().is_empty() {
            e.push("an automation type has no name".into());
        }
        match t.cap.as_str() {
            "Counts" => {
                if t.sending {
                    e.push(format!("{}: sending must start OFF", t.name));
                }
            }
            "Does not count" => {}
            other => e.push(format!(
                "{}: cap must be \"Counts\" or \"Does not count\", found \"{other}\"",
                t.name
            )),
        }
    }
    e
}

/// `{token}` names used in a text.
pub fn brace_tokens(text: &str) -> Vec<String> {
    tokens(text, '{', '}')
}

/// `[Field]` names used in a text.
pub fn bracket_tokens(text: &str) -> Vec<String> {
    tokens(text, '[', ']')
}

fn tokens(text: &str, open: char, close: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len_utf8()..];
        match after.find(close) {
            Some(j) => {
                let tok = after[..j].trim();
                if !tok.is_empty() && !tok.contains('\n') {
                    out.push(tok.to_string());
                }
                rest = &after[j + close.len_utf8()..];
            }
            None => break,
        }
    }
    out
}

/// `Reorder reminder` -> `reorder-reminder`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The automation-preset key a playbook `type` name maps to (new type, existing preset, or slug).
pub fn preset_key_for_type(name: &str) -> String {
    if let Some((_, k)) = NEW_AUTOMATION_TYPE_KEYS.iter().find(|(n, _)| *n == name) {
        return (*k).to_string();
    }
    if let Some((_, k)) = EXISTING_TYPE_KEYS.iter().find(|(n, _)| *n == name) {
        return (*k).to_string();
    }
    slug(name)
}

/// Normalize one v1 message to the library's stored message shape: `kind` mirrors `channel`, and
/// `delay_days` is the whole-day rounding kept for readers that still show days.
pub fn normalized_message(m: &MilestoneMsg) -> Value {
    let delay_days = (m.delay_minutes as f64 / 1440.0).round() as i32;
    json!({
        "id": m.id,
        "kind": m.channel,
        "channel": m.channel,
        "to": m.to,
        "when": m.when_text,
        "subject": m.subject,
        "body": m.body,
        "delay_minutes": m.delay_minutes,
        "delay_days": delay_days,
        "condition": m.condition,
    })
}

pub fn normalized_messages(p: &MilestonePlaybook) -> Vec<Value> {
    p.messages.iter().map(normalized_message).collect()
}

/// Seed the shared v1 vocabulary tables: the 7 automation types, the 43 fields and the 10 rules.
/// Idempotent — every row is refreshed from the embedded file.
pub async fn seed_shared(db: &PgPool) -> Result<usize, sqlx::Error> {
    let f = file();
    let mut n = 0usize;
    // The v1 categories take their place in the same category list the console filters by.
    for (i, name) in [
        "Lifecycle and retention",
        "Pipeline and revenue",
        "Service, feedback and advocacy",
    ]
    .iter()
    .enumerate()
    {
        sqlx::query(
            "INSERT INTO library_categories (name, position, industries, hide_general) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (name) DO NOTHING",
        )
        .bind(name)
        .bind(100 + i as i32)
        .bind(json!(["Any industry"]))
        .bind(json!([]))
        .execute(db)
        .await?;
        n += 1;
    }
    for (i, t) in f.automation_types.iter().enumerate() {
        let key = preset_key_for_type(&t.name);
        let counts = t.cap == "Counts";
        let group = match t.group.as_str() {
            "Sales" => "sales",
            "Service" => "service",
            _ => "ongoing",
        };
        sqlx::query(
            "INSERT INTO library_automation_types
                (preset_key, name, is_new, starts, sends, stops, cap, counts_toward_cap,
                 automation_group, sending, position, format, version)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
             ON CONFLICT (preset_key) DO UPDATE SET
                name = EXCLUDED.name, is_new = EXCLUDED.is_new, starts = EXCLUDED.starts,
                sends = EXCLUDED.sends, stops = EXCLUDED.stops, cap = EXCLUDED.cap,
                counts_toward_cap = EXCLUDED.counts_toward_cap,
                automation_group = EXCLUDED.automation_group, sending = EXCLUDED.sending,
                position = EXCLUDED.position, format = EXCLUDED.format, version = EXCLUDED.version,
                updated_at = now()",
        )
        .bind(&key)
        .bind(&t.name)
        .bind(t.is_new)
        .bind(&t.starts)
        .bind(&t.sends)
        .bind(&t.stops)
        .bind(&t.cap)
        .bind(counts)
        .bind(group)
        .bind(t.sending)
        .bind(i as i32)
        .bind(FORMAT)
        .bind(VERSION)
        .execute(db)
        .await?;
        n += 1;
    }
    for (i, name) in f.fields.iter().enumerate() {
        sqlx::query(
            "INSERT INTO library_fields (name, position) VALUES ($1, $2)
             ON CONFLICT (name) DO UPDATE SET position = EXCLUDED.position, updated_at = now()",
        )
        .bind(name)
        .bind(i as i32)
        .execute(db)
        .await?;
        n += 1;
    }
    for (i, body) in f.rules.iter().enumerate() {
        sqlx::query(
            "INSERT INTO library_rules (position, body, format) VALUES ($1, $2, $3)
             ON CONFLICT (position) DO UPDATE SET body = EXCLUDED.body, format = EXCLUDED.format,
                updated_at = now()",
        )
        .bind(i as i32)
        .bind(body)
        .bind(FORMAT)
        .execute(db)
        .await?;
        n += 1;
    }
    Ok(n)
}

/// The 7 new preset rows for the automation engine (seeded by `automation::presets::seed`).
pub fn automation_preset_steps() -> Vec<(String, String, &'static str, Value, String, bool, i32)> {
    // (preset_key, name, group, steps, schedule text, counts_toward_cap, sort_order)
    let f = file();
    f.automation_types
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let key = preset_key_for_type(&t.name);
            let group = match t.group.as_str() {
                "Sales" => "sales",
                "Service" => "service",
                _ => "ongoing",
            };
            let steps: Vec<Value> = {
                let pb = f
                    .playbooks
                    .iter()
                    .find(|p| p.types.iter().any(|ty| ty == &t.name));
                match pb {
                    Some(p) => p
                        .messages
                        .iter()
                        .filter(|m| matches!(m.channel.as_str(), "Email" | "Text" | "Task"))
                        .map(|m| {
                            json!({
                                "anchor": "trigger",
                                "offset_minutes": m.delay_minutes,
                                "channel": m.channel,
                                "to": m.to,
                                "condition": m.condition,
                                "subject": m.subject,
                                "body": m.body,
                            })
                        })
                        .collect(),
                    None => Vec::new(),
                }
            };
            (
                key,
                t.name.clone(),
                group,
                Value::Array(steps),
                t.sends.clone(),
                t.cap == "Counts",
                20 + i as i32,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_file_is_valid() {
        let f = parse(MILESTONE_JSON).expect("embedded milestone file must validate");
        assert_eq!(f.playbooks.len(), 13);
        assert_eq!(f.automation_types.len(), 7);
        assert_eq!(f.fields.len(), 43);
        assert_eq!(f.rules.len(), 10);
    }

    #[test]
    fn channels_and_counts_match_the_brief() {
        let f = file();
        let mut email = 0;
        let mut task = 0;
        let mut text = 0;
        let mut draft = 0;
        let mut action = 0;
        for p in &f.playbooks {
            for m in &p.messages {
                match m.channel.as_str() {
                    "Email" => email += 1,
                    "Task" => task += 1,
                    "Text" => text += 1,
                    "Draft" => draft += 1,
                    "Action" => action += 1,
                    other => panic!("unknown channel {other}"),
                }
            }
        }
        assert_eq!((email, task, text, draft, action), (30, 11, 2, 1, 2));
    }

    #[test]
    fn all_seven_new_types_have_a_seed_key_and_start_off() {
        let f = file();
        for t in &f.automation_types {
            assert!(
                NEW_AUTOMATION_TYPE_KEYS.iter().any(|(n, _)| *n == t.name),
                "{}",
                t.name
            );
            assert!(!t.sending, "{} must start with sending OFF", t.name);
        }
    }

    #[test]
    fn every_condition_is_known_and_validate_refuses_an_unknown_one() {
        let mut f = file().clone();
        assert!(validate(&f).is_empty());
        f.playbooks[0].messages[0].condition = Some("made_up_condition".into());
        let errs = validate(&f);
        assert!(
            errs.iter().any(|e| e.contains("unknown condition")),
            "{errs:?}"
        );
    }

    #[test]
    fn slug_and_type_keys() {
        assert_eq!(slug("Reorder reminder"), "reorder-reminder");
        assert_eq!(preset_key_for_type("Reorder reminder"), "reorder-reminder");
        assert_eq!(preset_key_for_type("Win-back"), "win-back");
    }

    #[test]
    fn normalized_message_keeps_condition_and_minutes() {
        let m = MilestoneMsg {
            channel: "Email".into(),
            to: "contact".into(),
            delay_minutes: -10080,
            when_text: "7 days before".into(),
            condition: Some("not_ordered".into()),
            subject: "s".into(),
            body: "b".into(),
            id: "x-1".into(),
        };
        let v = normalized_message(&m);
        assert_eq!(v["kind"], "Email");
        assert_eq!(v["condition"], "not_ordered");
        assert_eq!(v["delay_minutes"], -10080);
        assert_eq!(v["delay_days"], -7);
    }
}
