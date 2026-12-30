//! Decides where each incoming column goes, and turns a row into a contact.
//! Order for every column: known name -> a custom field you already have -> a new custom field.
use crate::{file::Table, schema::{self, CustomField}};
use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

pub const PLATFORMS: &[(&str, &str)] = &[
    ("highlevel", "HighLevel"), ("hubspot", "HubSpot"), ("pipedrive", "Pipedrive"), ("activecampaign", "ActiveCampaign"),
    ("mailchimp", "Mailchimp"), ("other", "another platform"),
];
/// More new fields than this and the rest wait for the user to decide, so one messy
/// export can't add hundreds of fields to an account.
pub const MAX_NEW_FIELDS: usize = 40;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Action {
    Field { field: String },
    Custom { field_id: Uuid },
    NewCustom { label: String, kind: String, #[serde(default)] options: Vec<String> },
    Skip,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Column {
    pub index: usize,
    pub header: String,
    pub samples: Vec<String>,
    pub filled: usize,
    pub action: Action,
    /// matched | existing_custom | new_custom | empty | sensitive | over_limit | chosen
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// fill_blanks | overwrite | skip
    pub duplicates: String,
    pub everyone_unsubscribed: bool,
    pub tag: String,
}
impl Default for Settings {
    fn default() -> Self { Self { duplicates: "fill_blanks".into(), everyone_unsubscribed: false, tag: String::new() } }
}

/// Targets that need logic, not just a column copy.
pub const SPECIAL: &[(&str, &str)] = &[
    ("full_name", "Full name (split into first and last)"),
    ("tags", "Tags"),
    ("notes", "Note on the contact"),
    ("email_opt_out", "Unsubscribed from email"),
    ("sms_opt_out", "Opted out of texts"),
    ("do_not_contact", "Do not contact (email and texts)"),
    ("email_opt_in", "Agreed to email"),
    ("sms_opt_in", "Agreed to texts"),
];

/// Header names seen in exports -> importer field. Compared after `norm`.
/// ADD A LINE HERE whenever a customer's export has a name we miss.
const ALIASES: &[(&str, &[&str])] = &[
    ("email", &["email", "email address", "e mail", "primary email", "email 1", "email work", "work email", "email 1 value", "primary email address"]),
    ("first_name", &["first name", "firstname", "given name", "fname", "first"]),
    ("last_name", &["last name", "lastname", "surname", "family name", "lname", "last"]),
    ("full_name", &["name", "full name", "contact name", "customer name", "client name"]),
    ("phone", &["phone", "phone number", "primary phone", "mobile", "mobile phone", "mobile phone number", "mobile number", "cell", "cell phone", "telephone", "phone 1", "phone mobile", "phone work", "work phone", "phone 1 value"]),
    ("company", &["company", "company name", "business name", "business", "organization", "organisation", "account", "account name", "associated company"]),
    ("job_title", &["job title", "title", "position", "role"]),
    ("address", &["address", "street address", "street", "address 1", "address line 1", "address1", "mailing address"]),
    ("city", &["city", "town"]),
    ("state", &["state", "state region", "region", "province", "state province"]),
    ("postal_code", &["postal code", "zip", "zip code", "zipcode", "postcode", "zip postal code"]),
    ("country", &["country", "country region"]),
    ("website", &["website", "website url", "url", "web site"]),
    ("source", &["source", "lead source", "original source", "contact source"]),
    ("tags", &["tags", "tag", "labels", "label"]),
    ("notes", &["notes", "note", "comments", "comment"]),
    ("do_not_contact", &["dnd", "do not contact", "do not disturb", "dnc"]),
    ("email_opt_out", &["unsubscribed from all email", "opted out of all email", "email opt out", "unsubscribed", "unsub time", "clean time", "email unsubscribed", "opted out of email", "dnd email"]),
    ("sms_opt_out", &["sms opt out", "text opt out", "opted out of sms", "opted out of texts", "sms unsubscribed", "do not text", "dnd sms"]),
    ("email_opt_in", &["email opt in", "optin time", "email consent", "email marketing consent", "accepts email marketing", "accepts marketing", "marketing status", "email subscription status", "email marketing status", "subscribed"]),
    ("sms_opt_in", &["sms opt in", "sms consent", "text consent", "accepts sms marketing", "sms marketing status"]),
];
const SENSITIVE: &[&str] = &["ssn", "social security", "credit card", "card number", "cvv", "cvc", "password", "bank account", "routing number", "account number", "passport", "driver license", "drivers license", "driver s license"];

pub fn norm(s: &str) -> String {
    s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn is_target(f: &str) -> bool { SPECIAL.iter().any(|s| s.0 == f) || schema::FIELDS.iter().any(|s| s.0 == f) }
/// Several columns may feed these; every other field takes exactly one column.
fn repeatable(f: &str) -> bool { matches!(f, "tags" | "notes" | "email_opt_out" | "sms_opt_out" | "do_not_contact" | "email_opt_in" | "sms_opt_in") }

fn alias(header: &str) -> Option<(&'static str, usize)> {
    let n = norm(header);
    let mut tries = vec![n.clone()];
    for p in ["person ", "contact ", "lead "] { if let Some(r) = n.strip_prefix(p) { tries.push(r.to_string()) } }
    tries.iter().find_map(|t| ALIASES.iter().find_map(|(f, names)| names.iter().position(|a| a == t).map(|i| (*f, i))))
        .filter(|(f, _)| is_target(f))
}

pub fn auto_map(t: &Table, existing: &[CustomField]) -> Vec<Column> {
    let mut cols: Vec<Column> = t.headers.iter().enumerate().map(|(i, h)| {
        let vals: Vec<&str> = t.rows.iter().map(|r| r.cells[i].as_str()).filter(|v| !v.is_empty()).collect();
        let mut samples: Vec<String> = vec![];
        for v in &vals { let s: String = v.chars().take(60).collect(); if !samples.contains(&s) { samples.push(s) } if samples.len() == 3 { break } }
        Column { index: i, header: h.clone(), samples, filled: vals.len(), action: Action::Skip, reason: "empty".into() }
    }).collect();

    // Best header wins when two columns fit the same field (e.g. "Phone" beats "Mobile").
    let mut winner: HashMap<&str, (usize, usize)> = HashMap::new();
    for c in cols.iter().filter(|c| c.filled > 0) {
        if let Some((f, rank)) = alias(&c.header) {
            if !repeatable(f) && winner.get(f).is_none_or(|w| rank < w.1) { winner.insert(f, (c.index, rank)); }
        }
    }
    // With separate first/last columns, a "Name" column is just a repeat.
    let split_names = winner.contains_key("first_name") && winner.contains_key("last_name");
    let mut used: HashSet<Uuid> = HashSet::new();
    let mut labels: HashSet<String> = HashSet::new();
    let mut fresh = 0;
    for c in cols.iter_mut().filter(|c| c.filled > 0) {
        let n = norm(&c.header);
        let is = |a: Action, r: &str| (a, r.to_string());
        let hit = alias(&c.header).filter(|(f, _)| repeatable(f) || winner.get(f).is_some_and(|w| w.0 == c.index));
        (c.action, c.reason) = if SENSITIVE.iter().any(|s| format!(" {n} ").contains(&format!(" {s} "))) {
            is(Action::Skip, "sensitive")
        } else if let Some((f, _)) = hit.filter(|(f, _)| !(*f == "full_name" && split_names)) {
            is(Action::Field { field: f.into() }, "matched")
        } else if let Some(e) = existing.iter().find(|e| norm(&e.label) == n && !used.contains(&e.id)) {
            used.insert(e.id);
            is(Action::Custom { field_id: e.id }, "existing_custom")
        } else {
            let (kind, options) = guess(&c.header, t.rows.iter().map(|r| r.cells[c.index].as_str()));
            let mut label = c.header.clone();
            let mut k = 2;
            while !labels.insert(norm(&label)) || existing.iter().any(|e| norm(&e.label) == norm(&label)) { label = format!("{} {k}", c.header); k += 1 }
            if fresh >= MAX_NEW_FIELDS { is(Action::Skip, "over_limit") }
            else { fresh += 1; is(Action::NewCustom { label, kind: kind.into(), options }, "new_custom") }
        };
    }
    cols
}

/// Checks what the user sent back. Headers, samples and indexes always come from our copy.
pub fn apply_choices(plan: &mut [Column], choices: &[(usize, Action)], existing: &[CustomField]) -> Result<(), String> {
    for (i, a) in choices {
        let c = plan.iter_mut().find(|c| c.index == *i).ok_or("Unknown column.")?;
        if c.action != *a { c.action = a.clone(); c.reason = "chosen".into() }
    }
    let (mut f, mut ids, mut labels) = (HashSet::new(), HashSet::new(), HashSet::new());
    for c in plan.iter_mut() {
        match &mut c.action {
            Action::Skip => {}
            Action::Field { field } => {
                if !is_target(field) { return Err(format!("\"{}\" is matched to a field that doesn't exist.", c.header)) }
                if !repeatable(field) && !f.insert(field.clone()) { return Err(format!("Two columns are both matched to {}. Change one of them.", label_of(field))) }
            }
            Action::Custom { field_id } => {
                if !existing.iter().any(|e| e.id == *field_id) { return Err(format!("\"{}\" is matched to a custom field that no longer exists.", c.header)) }
                if !ids.insert(*field_id) { return Err(format!("Two columns are matched to the same custom field (\"{}\").", c.header)) }
            }
            Action::NewCustom { label, kind, .. } => {
                *label = label.trim().chars().take(80).collect();
                if norm(label).is_empty() { return Err(format!("Give the new field for \"{}\" a name.", c.header)) }
                if !labels.insert(norm(label)) { return Err(format!("Two new fields are both called \"{label}\".")) }
                if !matches!(kind.as_str(), "text" | "number" | "date" | "yes_no" | "dropdown") { return Err("Unknown field type.".into()) }
            }
        }
    }
    let mapped = |n: &str| plan.iter().any(|c| matches!(&c.action, Action::Field { field } if field == n));
    if !["email", "phone", "full_name", "first_name", "last_name"].iter().any(|n| mapped(n)) {
        return Err("Match at least one column to a name, email or phone.".into())
    }
    Ok(())
}

pub fn label_of(field: &str) -> &str {
    schema::FIELDS.iter().find(|f| f.0 == field).map(|f| f.2).or(SPECIAL.iter().find(|f| f.0 == field).map(|f| f.1)).unwrap_or(field)
}

// ---------- reading values ----------

fn yes_no(v: &str) -> Option<bool> {
    match v.to_lowercase().as_str() { "yes" | "y" | "true" => Some(true), "no" | "n" | "false" => Some(false), _ => None }
}
fn number(v: &str) -> Option<String> {
    let s = v.trim_start_matches('$').replace(',', "");
    let d = s.strip_prefix('-').unwrap_or(&s);
    let ok = !d.is_empty() && d.chars().all(|c| c.is_ascii_digit() || c == '.') && d.matches('.').count() <= 1
        && d.chars().any(|c| c.is_ascii_digit()) && d.len() <= 15
        && !(d.len() > 1 && d.starts_with('0') && !d.starts_with("0."));   // 01234 is a code, not a number
    ok.then_some(s)
}
fn date(v: &str, day_first: bool) -> Option<String> {
    let v = v.trim();
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(v) { return Some(d.format("%Y-%m-%d").to_string()) }
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(v, f) { return Some(d.date().to_string()) }
    }
    let first = v.split(' ').next().unwrap_or(v);
    let slash: &[&str] = if day_first { &["%d/%m/%Y", "%d-%m-%Y", "%d.%m.%Y"] } else { &["%m/%d/%Y", "%m-%d-%Y", "%d.%m.%Y"] };
    let year4 = |p: &NaiveDate| (1800..2200).contains(&chrono::Datelike::year(p));
    ["%Y-%m-%d", "%Y/%m/%d"].iter().chain(slash).find_map(|f| NaiveDate::parse_from_str(first, f).ok().filter(year4))
        .or_else(|| ["%b %d, %Y", "%B %d, %Y", "%d %b %Y", "%d %B %Y", "%b %d %Y"].iter().find_map(|f| NaiveDate::parse_from_str(v, f).ok().filter(year4)))
        .map(|d| d.to_string())
}
/// 13/02/2026 can only be day-first; one such value settles the whole column. US order otherwise.
pub fn day_first<'a>(vals: impl Iterator<Item = &'a str>) -> bool {
    vals.filter_map(|v| v.split(['/', '-']).next()?.parse::<u32>().ok()).any(|n| (13..=31).contains(&n))
}

/// Picks a type for a new custom field by looking at every value in the column.
fn guess<'a>(header: &str, vals: impl Iterator<Item = &'a str> + Clone) -> (&'static str, Vec<String>) {
    let vals = vals.filter(|v| !v.is_empty());
    let df = day_first(vals.clone());
    if vals.clone().all(|v| yes_no(v).is_some()) { return ("yes_no", vec![]) }
    if vals.clone().all(|v| date(v, df).is_some()) { return ("date", vec![]) }
    let h = format!(" {} ", norm(header));
    let code = [" id ", " phone ", " fax ", " zip ", " code ", " number "].iter().any(|w| h.contains(w));
    if !code && vals.clone().all(|v| number(v).is_some()) { return ("number", vec![]) }
    let n = vals.clone().count();
    let mut distinct: Vec<&str> = vec![];
    for v in vals { if !distinct.contains(&v) { distinct.push(v); if distinct.len() > 10 { break } } }
    if !code && n >= 20 && distinct.len() <= 10 && distinct.len() * 5 <= n && distinct.iter().all(|d| d.chars().count() <= 40) {
        distinct.sort();
        return ("dropdown", distinct.into_iter().map(String::from).collect())
    }
    ("text", vec![])
}

/// Digits only, without a leading US 1. Used to compare phones.
pub fn phone_key(v: &str) -> String {
    let d: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() == 11 && d.starts_with('1') { d[1..].into() } else { d }
}
fn phone(v: &str) -> Option<String> {
    let main = v.to_lowercase();
    let main = main.split(['x', ',', ';', '/']).next().unwrap_or("").trim().to_string();   // drops "x123" and second numbers
    if main.chars().any(|c| c.is_alphabetic()) { return None }
    let d: String = main.chars().filter(|c| c.is_ascii_digit()).collect();
    if main.starts_with('+') { return (8..=15).contains(&d.len()).then(|| format!("+{d}")) }
    match d.len() { 10 => Some(format!("+1{d}")), 11 if d.starts_with('1') => Some(format!("+{d}")), _ => None }
}
fn email(v: &str) -> Option<String> {
    let v = v.split([';', ',']).next()?.trim().to_lowercase();
    let (a, b) = v.split_once('@')?;
    (!a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.') && !b.contains('@') && !v.contains(char::is_whitespace)).then_some(v)
}

/// Some(true) = opted out, Some(false) = the column says they did not, None = can't tell.
fn opted_out(v: &str) -> Option<bool> {
    match norm(v).as_str() {
        "yes" | "y" | "true" | "1" | "unsubscribed" | "opted out" | "opt out" | "dnd" | "bounced" | "cleaned" | "on" | "enabled" | "x" => Some(true),
        "no" | "n" | "false" | "0" | "subscribed" | "opted in" | "active" | "off" | "disabled" | "none" => Some(false),
        _ if date(v, false).is_some() || date(v, true).is_some() => Some(true),
        _ => None,
    }
}
fn opted_in(v: &str) -> Option<bool> {
    match norm(v).as_str() {
        "yes" | "y" | "true" | "1" | "subscribed" | "opted in" | "opt in" | "active" => Some(true),
        "no" | "n" | "false" | "0" | "unsubscribed" | "opted out" | "opt out" | "bounced" | "cleaned" => Some(false),
        _ if date(v, false).is_some() || date(v, true).is_some() => Some(true),
        _ => None,
    }
}

// ---------- row -> contact ----------

#[derive(Default, Debug)]
pub struct Draft {
    pub fields: BTreeMap<String, String>,
    pub tags: Vec<String>,
    pub notes: Vec<String>,
    /// (column index, value)
    pub custom: Vec<(usize, String)>,
    pub warnings: Vec<String>,
    pub reject: Option<String>,
}

/// Per-column facts worked out once: field type of the target, and date order.
pub struct Prep { kind: Vec<String>, day_first: Vec<bool> }
pub fn prepare(t: &Table, plan: &[Column], existing: &[CustomField]) -> Prep {
    let kind = plan.iter().map(|c| match &c.action {
        Action::NewCustom { kind, .. } => kind.clone(),
        Action::Custom { field_id } => existing.iter().find(|e| e.id == *field_id).map(|e| e.kind.clone()).unwrap_or("text".into()),
        _ => String::new(),
    }).collect::<Vec<_>>();
    let df = plan.iter().zip(&kind).map(|(c, k)| k == "date" && day_first(t.rows.iter().map(|r| r.cells[c.index].as_str()))).collect();
    Prep { kind, day_first: df }
}

pub fn convert(cells: &[String], plan: &[Column], prep: &Prep, s: &Settings) -> Draft {
    let mut d = Draft::default();
    let (mut eout, mut sout, mut ein, mut sin) = (s.everyone_unsubscribed, s.everyone_unsubscribed, false, false);
    let mut full = None;
    for (i, c) in plan.iter().enumerate() {
        let v = cells[c.index].as_str();
        if v.is_empty() { continue }
        match &c.action {
            Action::Skip => {}
            Action::Field { field } => match field.as_str() {
                "email" => match email(v) {
                    Some(e) => { d.fields.insert("email".into(), e); }
                    None => d.warnings.push(format!("\"{v}\" is not a valid email, so it was left out")),
                },
                "phone" => match phone(v) {
                    Some(p) => { d.fields.insert("phone".into(), p); }
                    None => d.warnings.push(format!("\"{v}\" is not a complete phone number, so it was left out")),
                },
                "full_name" => full = Some(v),
                "tags" => for t in v.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()) {
                    if !d.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) { d.tags.push(t.into()) }
                },
                "notes" => d.notes.push(v.into()),
                // Unclear opt-out wording counts as opted out: messaging someone who said no is the worse mistake.
                "email_opt_out" | "sms_opt_out" | "do_not_contact" => {
                    let o = opted_out(v).unwrap_or_else(|| { d.warnings.push(format!("\"{}\" says \"{v}\", so this contact was treated as opted out", c.header)); true });
                    if field != "sms_opt_out" { eout |= o }
                    if field != "email_opt_out" { sout |= o }
                }
                "email_opt_in" | "sms_opt_in" => match opted_in(v) {
                    Some(y) if field == "email_opt_in" => { ein |= y; eout |= !y }
                    Some(y) => { sin |= y; sout |= !y }
                    None => d.warnings.push(format!("\"{}\" says \"{v}\", so consent was left as unknown", c.header)),
                },
                f => { d.fields.insert(f.into(), v.into()); }
            },
            Action::Custom { .. } | Action::NewCustom { .. } => {
                let val = match prep.kind[i].as_str() {
                    "number" => number(v),
                    "date" => date(v, prep.day_first[i]),
                    "yes_no" => yes_no(v).or(match v { "1" => Some(true), "0" => Some(false), _ => None }).map(|b| if b { "yes" } else { "no" }.to_string()),
                    _ => Some(v.to_string()),
                };
                match val {
                    Some(x) => d.custom.push((c.index, x)),
                    // Never drop it silently: keep the original text as a note.
                    None => {
                        d.warnings.push(format!("\"{v}\" doesn't fit the {} field \"{}\", so it was saved as a note", prep.kind[i].replace('_', "/"), c.header));
                        d.notes.push(format!("{}: {v}", c.header));
                    }
                }
            }
        }
    }
    if let Some(n) = full {
        let (a, b) = n.split_once(' ').unwrap_or((n, ""));
        for (k, v) in [("first_name", a), ("last_name", b.trim())] {
            if !v.is_empty() && !d.fields.contains_key(k) { d.fields.insert(k.into(), v.into()); }
        }
    }
    if !["email", "phone", "first_name", "last_name"].iter().any(|k| d.fields.contains_key(*k)) {
        d.reject = Some("No usable name, email or phone".into());
    }
    let status = |out: bool, yes: bool| if out { schema::UNSUBSCRIBED } else if yes { schema::SUBSCRIBED } else { schema::UNKNOWN };
    d.fields.insert("email_status".into(), status(eout, ein).into());
    d.fields.insert("sms_status".into(), status(sout, sin).into());
    if !s.tag.trim().is_empty() && !d.tags.iter().any(|t| t.eq_ignore_ascii_case(s.tag.trim())) { d.tags.push(s.tag.trim().into()) }
    d
}

// ---------- duplicates ----------

/// Finds the contact a row belongs to. Email first. Phone only when one side has no
/// email, because couples and offices often share a number.
#[derive(Default)]
pub struct Matcher { email: HashMap<String, Uuid>, phone: HashMap<String, Vec<(Uuid, bool)>> }
impl Matcher {
    pub fn add(&mut self, id: Uuid, email: Option<&str>, phone: Option<&str>) {
        if let Some(e) = email.filter(|e| !e.is_empty()) { self.email.entry(e.to_lowercase()).or_insert(id); }
        if let Some(p) = phone.map(phone_key).filter(|p| !p.is_empty()) {
            let l = self.phone.entry(p).or_default();
            match l.iter_mut().find(|x| x.0 == id) { Some(x) => x.1 |= email.is_some(), None => l.push((id, email.is_some())) }
        }
    }
    pub fn find(&self, d: &Draft) -> Option<Uuid> {
        let e = d.fields.get("email");
        if let Some(id) = e.and_then(|e| self.email.get(e)) { return Some(*id) }
        let l = self.phone.get(&phone_key(d.fields.get("phone")?))?;
        l.iter().find(|x| e.is_none() || !x.1).map(|x| x.0)
    }
}
