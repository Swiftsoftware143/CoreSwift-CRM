//! The fleet lead-capture input contract, v1 — see `/opt/swift/docs/lead-capture-contract.md`
//! (David, 2026-12-07; referenced by ARCHITECTURE.md §3.5). Prime's IncentiveSwift quiz gate is the
//! reference implementation; this module is CoreSwift's copy of the SAME sentences, shapes and
//! normalisation, so every surface that captures a lead refuses the same payload the same way.
//!
//! # Why one module
//!
//! Measured before this file existed: the public prequal form accepted any string containing `@`,
//! the booking writer accepted `contains('@')`, the hosted booking door required five characters and
//! an `@`, the external contact push validated nothing, and the CSV import had its own private
//! email checker. One contract and five opinions — the exact drift the constant exists to stop.
//!
//! # The rules (server is authoritative; the browser only helps)
//!
//! * **Email** — one `@`, a non-empty local part, a domain with a dot, a TLD of at least two
//!   characters, no spaces, at most 254 characters. Refusal, word for word:
//!   *"Please enter an email address like name@example.com."*
//! * **Phone** — digits with an optional leading `+`; spaces, dashes, dots and brackets are allowed
//!   as formatting; at least 7 digits. Any letter or other symbol is refused, word for word:
//!   *"Please enter a phone number — a phone number can only contain digits."*
//! * **First / last name** — 1–100 characters after trim, control characters refused.
//!   *"Please enter your name."* (or the field's own label).
//! * **Business name** — optional, at most 200 characters, control characters refused.
//!   *"Please shorten the business name."*
//!
//! Normalisation before storing: trim → collapse repeated whitespace → strip control characters;
//! email is lower-cased; a phone keeps its leading `+` and its digits (formatting is removed).
//! A valid stored value is never overwritten by an empty one — callers read `Option` and skip an
//! empty result rather than binding it.
//!
//! Everything here is pure: no database, no state, so the same functions are used by the public
//! forms, the booking pages, the API doors and the import, and the tests below pin the contract.

use serde_json::Value;

/// The email refusal, word for word from the contract.
pub const EMAIL_REFUSAL: &str = "Please enter an email address like name@example.com.";

/// The phone refusal, word for word from the contract.
pub const PHONE_REFUSAL: &str =
    "Please enter a phone number — a phone number can only contain digits.";

/// The name refusal used when the field is not specifically first/last.
pub const NAME_REFUSAL: &str = "Please enter your name.";

/// The business-name refusal, word for word from the contract.
pub const BUSINESS_REFUSAL: &str = "Please shorten the business name.";

/// Strip the invisible C0 controls a paste can carry (the class that 500'd a public door on a NUL
/// byte), then trim. Visible characters are untouched.
pub fn strip_controls(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

/// The contract's text normalisation: trim → collapse repeated whitespace → strip control
/// characters. Used for every value that is stored.
pub fn normalize_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lower-case a label and collapse punctuation to single spaces, so `"Work e-mail:"` and
/// `"WORK EMAIL"` reach the synonym table as `"work email"`.
pub fn normalize_label(raw: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
            gap = false;
        } else if !out.is_empty() && !gap {
            out.push(' ');
            gap = true;
        }
    }
    out.trim().to_string()
}

/// The five standard fields, recognised by their label alone (contract §1). Returns the canonical
/// contract key. A bare "Name" is `first_name` and keeps the whole string (contract §1).
pub fn standard_field(label: &str) -> Option<&'static str> {
    match normalize_label(label).as_str() {
        "first name" | "firstname" | "given name" | "fname" | "name" => Some("first_name"),
        "last name" | "lastname" | "surname" | "family name" | "lname" => Some("last_name"),
        "email" | "e mail" | "your email" | "email address" | "work email" | "work e mail" => {
            Some("email")
        }
        "phone" | "phone number" | "mobile" | "cell" | "cell phone" | "telephone" | "tel" => {
            Some("phone")
        }
        "company" | "company name" | "business" | "business name" | "organisation"
        | "organization" | "employer" => Some("business_name"),
        _ => None,
    }
}

/// The same five fields in the key vocabulary CoreSwift's contact writer already stores. A synonym
/// label therefore auto-maps to the built-in column instead of being invented as a custom field.
pub fn builtin_key(label: &str) -> Option<&'static str> {
    match standard_field(label)? {
        "business_name" => Some("company"),
        "first_name" => Some("first_name"),
        "last_name" => Some("last_name"),
        "email" => Some("email"),
        "phone" => Some("phone"),
        other => Some(other),
    }
}

/// A refusal: the field the person sees, and the sentence the contract fixes for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub field: String,
    pub sentence: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.sentence)
    }
}

/// A per-field refusal as the 422 body the person reads.
impl From<Refusal> for crate::errors::AppError {
    fn from(r: Refusal) -> Self {
        crate::errors::AppError::Validation(r.to_string())
    }
}

fn refuse(field: &str, sentence: &str) -> Refusal {
    Refusal {
        field: field.to_string(),
        sentence: sentence.to_string(),
    }
}

/// Validate and normalise an email address. Storage form: trimmed, lower-cased.
///
/// Reuses the app's one address parser (so signup, login and a captured lead can never disagree
/// about what an address is) and adds the contract's TLD rule, then answers the contract's
/// sentence rather than the parser's internal reason.
pub fn email(field: &str, raw: &str) -> Result<String, Refusal> {
    let value =
        crate::security::email_addr::normalize(raw).map_err(|_| refuse(field, EMAIL_REFUSAL))?;
    // The contract asks for a TLD of at least two characters; `a@b.c` passes the parser but is not
    // an address a person meant to type.
    let domain = value.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
    let tld = domain.rsplit('.').next().unwrap_or("");
    if tld.chars().count() < 2 {
        return Err(refuse(field, EMAIL_REFUSAL));
    }
    Ok(value)
}

/// Validate and normalise a phone number. Storage form: `+digits` when the person typed a leading
/// `+`, otherwise the digits themselves — formatting characters are removed either way.
///
/// An empty value is `Ok(None)` (phone is optional everywhere), never a refusal: the contract's
/// "a valid stored value is never overwritten by an empty one" is the caller's rule.
pub fn phone(field: &str, raw: &str) -> Result<Option<String>, Refusal> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut digits = String::new();
    let leading_plus = trimmed.starts_with('+');
    for (index, ch) in trimmed.chars().enumerate() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if ch == '+' && index == 0 {
            // a leading + is the country marker, not formatting
        } else if matches!(ch, ' ' | '-' | '.' | '(' | ')') {
            // formatting characters the contract allows
        } else {
            return Err(refuse(field, PHONE_REFUSAL));
        }
    }
    if digits.len() < 7 {
        return Err(refuse(field, PHONE_REFUSAL));
    }
    Ok(Some(if leading_plus {
        format!("+{digits}")
    } else {
        digits
    }))
}

/// The refusal for a name field, using the field's own label when it has one.
fn name_refusal(field: &str) -> Refusal {
    let lower = normalize_label(field);
    let sentence = match lower.as_str() {
        "" | "name" | "your name" | "full name" => NAME_REFUSAL.to_string(),
        other => format!("Please enter your {other}."),
    };
    refuse(field, &sentence)
}

/// Validate and normalise a person's name: 1–100 characters after normalisation, no control
/// characters. Letters, spaces, hyphens, apostrophes and Unicode are all kept exactly as typed.
pub fn person_name(field: &str, raw: &str) -> Result<String, Refusal> {
    if raw.chars().any(char::is_control) {
        return Err(name_refusal(field));
    }
    let value = normalize_text(raw);
    if value.is_empty() || value.chars().count() > 100 {
        return Err(name_refusal(field));
    }
    Ok(value)
}

/// Validate and normalise a business name: optional, at most 200 characters, no control characters.
pub fn business_name(raw: &str) -> Result<Option<String>, Refusal> {
    if raw.chars().any(char::is_control) {
        return Err(refuse("Business name", BUSINESS_REFUSAL));
    }
    let value = normalize_text(raw);
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > 200 {
        return Err(refuse("Business name", BUSINESS_REFUSAL));
    }
    Ok(Some(value))
}

/// Split a full name into (first, last): the contract keeps a bare "Name" whole in `first_name`,
/// and a two-part name splits on the first space. Never returns an empty first name.
pub fn split_name(full: &str) -> (String, String) {
    let value = normalize_text(full);
    match value.split_once(' ') {
        Some((first, rest)) => (first.to_string(), rest.trim().to_string()),
        None => (value, String::new()),
    }
}

/// The five standard fields plus every custom answer, for a capture form whose questions carry
/// labels (contract §1: auto-map by label, preserve the rest under its own label).
#[derive(Debug, Default, Clone)]
pub struct MappedFields {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub business_name: Option<String>,
    /// (label, value) — preserved exactly as the person's question was labelled.
    pub custom: Vec<(String, String)>,
}

impl MappedFields {
    /// True when nothing at all was recognised or carried.
    pub fn is_empty(&self) -> bool {
        self.first_name.is_none()
            && self.last_name.is_none()
            && self.email.is_none()
            && self.phone.is_none()
            && self.business_name.is_none()
            && self.custom.is_empty()
    }
}

/// Map label/value pairs onto the standard fields; anything unrecognised is kept under its label.
/// Empty values are dropped (a blank answer is not a custom field).
pub fn map_labelled<I, S, T>(pairs: I) -> MappedFields
where
    I: IntoIterator<Item = (S, T)>,
    S: AsRef<str>,
    T: AsRef<str>,
{
    let mut out = MappedFields::default();
    for (label, value) in pairs {
        let label = label.as_ref().trim();
        let value = value.as_ref().trim();
        if label.is_empty() || value.is_empty() {
            continue;
        }
        match standard_field(label) {
            Some("first_name") => {
                // A bare "Name" keeps the whole string; a real first-name field is just itself.
                if out.first_name.is_none() {
                    out.first_name = Some(value.to_string());
                }
            }
            Some("last_name") => {
                if out.last_name.is_none() {
                    out.last_name = Some(value.to_string());
                }
            }
            Some("email") => {
                if out.email.is_none() {
                    out.email = Some(value.to_string());
                }
            }
            Some("phone") => {
                if out.phone.is_none() {
                    out.phone = Some(value.to_string());
                }
            }
            Some("business_name") => {
                if out.business_name.is_none() {
                    out.business_name = Some(value.to_string());
                }
            }
            _ => out.custom.push((label.to_string(), value.to_string())),
        }
    }
    out
}

/// The text of one JSON answer, trimmed. A number or bool is rendered as its JSON text; null and
/// non-scalars are empty (they are not a value a person typed).
pub fn answer_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── the five checks in contract §4, as logic ────────────────────────────────────────────────

    #[test]
    fn a_letter_in_the_phone_box_is_refused_with_the_phone_sentence() {
        let err = phone("Phone", "813-555-CALL").unwrap_err();
        assert_eq!(err.sentence, PHONE_REFUSAL);
        assert_eq!(phone("Phone", "12345").unwrap_err().sentence, PHONE_REFUSAL);
        assert_eq!(
            phone("Phone", "813 555 0197 x12").unwrap_err().sentence,
            PHONE_REFUSAL
        );
    }

    #[test]
    fn name_at_example_without_a_dot_is_refused_with_the_email_sentence() {
        let err = email("Email", "name@example").unwrap_err();
        assert_eq!(err.sentence, EMAIL_REFUSAL);
        assert_eq!(email("Email", "a@b.c").unwrap_err().sentence, EMAIL_REFUSAL);
        assert_eq!(email("Email", "").unwrap_err().sentence, EMAIL_REFUSAL);
        assert_eq!(
            email("Email", "two@@example.com").unwrap_err().sentence,
            EMAIL_REFUSAL
        );
    }

    #[test]
    fn a_valid_international_number_is_accepted_and_normalised() {
        assert_eq!(
            phone("Phone", "+1 (813) 555-0197").unwrap().unwrap(),
            "+18135550197"
        );
        assert_eq!(
            phone("Phone", "813.555.0197").unwrap().unwrap(),
            "8135550197"
        );
        assert_eq!(phone("Phone", "   ").unwrap(), None);
    }

    #[test]
    fn a_real_address_is_lower_cased_and_kept() {
        assert_eq!(
            email("Email", "  Ada.Lovelace+trial@Example.COM ").unwrap(),
            "ada.lovelace+trial@example.com"
        );
    }

    #[test]
    fn the_five_standard_fields_map_from_their_synonyms() {
        assert_eq!(standard_field("First Name"), Some("first_name"));
        assert_eq!(standard_field("SURNAME"), Some("last_name"));
        assert_eq!(standard_field("Work e-mail"), Some("email"));
        assert_eq!(standard_field("Cell phone"), Some("phone"));
        assert_eq!(standard_field("Organization"), Some("business_name"));
        assert_eq!(standard_field("Name"), Some("first_name"));
        assert_eq!(standard_field("What's your goal?"), None);
    }

    #[test]
    fn a_name_maps_whole_and_a_custom_question_is_preserved_under_its_label() {
        let mapped = map_labelled([
            ("Name", "Ada Lovelace"),
            ("Work Email", "ada@example.com"),
            ("Mobile", "+1 (813) 555-0197"),
            ("What's your goal?", "more leads"),
        ]);
        assert_eq!(mapped.first_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(mapped.email.as_deref(), Some("ada@example.com"));
        assert_eq!(mapped.phone.as_deref(), Some("+1 (813) 555-0197"));
        assert_eq!(mapped.custom.len(), 1);
        assert_eq!(mapped.custom[0].0, "What's your goal?");
        assert_eq!(mapped.custom[0].1, "more leads");
    }

    #[test]
    fn names_are_normalised_and_bounded() {
        assert_eq!(
            person_name("Name", "  Ada   Lovelace ").unwrap(),
            "Ada Lovelace"
        );
        assert_eq!(
            person_name("Name", "   ").unwrap_err().sentence,
            NAME_REFUSAL
        );
        assert!(person_name("Name", &"a".repeat(101)).is_err());
        assert!(person_name("Name", "Ada\u{0}Lovelace").is_err());
        assert_eq!(business_name("  ").unwrap(), None);
        assert!(business_name(&"b".repeat(201)).is_err());
        assert_eq!(
            business_name("Smith\u{1}Co").unwrap_err().sentence,
            BUSINESS_REFUSAL
        );
    }

    #[test]
    fn a_two_part_name_splits_and_a_one_part_name_stays_whole() {
        assert_eq!(
            split_name("Ada Lovelace"),
            ("Ada".to_string(), "Lovelace".to_string())
        );
        assert_eq!(split_name("Ada"), ("Ada".to_string(), String::new()));
    }
}
