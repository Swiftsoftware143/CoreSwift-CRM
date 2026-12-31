//! The merge-token catalogue — ONE vocabulary for every surface that prints a business detail.
//!
//! David, 2026-12-08 (kanban t_f88afff0): *"where do merge fields pull from — there must be one place
//! holding business name, address, phone, website, logo, etc."*
//!
//! The answer this module encodes:
//!
//! * **`business.*` and `sender.*` come from `tenant_business_profile`** — one record per workspace,
//!   written only by `PUT /api/business-profile` (see [`crate::business_profile`]). Nothing else stores
//!   a company phone: change it once there and every signature, email, broadcast, automation and AI
//!   draft prints the new number.
//! * **`business.logo_url` comes from the branding record** (`Branding::resolve_logo_url`), the ONE logo
//!   per workspace, because that is the image the mailer already embeds as an inline MIME part. Copying
//!   the bytes into a second table would give a workspace two logos that can disagree.
//! * **`contact.*` comes from the contact the message is for**, so a template asks for
//!   `{{contact.first_name}}` instead of the author typing "John".
//! * **`object.*` is whatever the sending surface knows about the thing being talked about** (a
//!   product, an order, a listing) and is supplied by the caller as a flat string map.
//!
//! The catalogue is DATA ([`CATALOG`]), and it is what the editor lists, what the AI draft prompt
//! carries, and what the enforcer in [`render`] uses: a token outside the catalogue is NOT silently
//! left in the message — it is replaced with the token's fallback (empty unless the catalogue says
//! otherwise) and reported to the caller as unresolved, so a typo is visible before the mail leaves.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// One token in the catalogue.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TokenDef {
    /// The exact text an author types, without braces, e.g. `business.phone`.
    pub token: &'static str,
    /// Plain English for the editor.
    pub label: &'static str,
    /// Which record it reads — shown in the editor so "where does this come from" is answerable.
    pub group: &'static str,
    /// What it renders for a workspace that has not filled the field in.
    pub fallback: &'static str,
    pub example: &'static str,
}

/// The catalogue. Ordered by the group order a person scans: the contact first (it is the variable),
/// then the business (it is the constant), then the platform.
pub const CATALOG: &[TokenDef] = &[
    // ── Contact: the person the message is FOR ──────────────────────────────────────────────────
    TokenDef {
        token: "contact.first_name",
        label: "First name",
        group: "Contact",
        fallback: "there",
        example: "John",
    },
    TokenDef {
        token: "contact.last_name",
        label: "Last name",
        group: "Contact",
        fallback: "",
        example: "Smith",
    },
    TokenDef {
        token: "contact.full_name",
        label: "Full name",
        group: "Contact",
        fallback: "there",
        example: "John Smith",
    },
    TokenDef {
        token: "contact.email",
        label: "Email address",
        group: "Contact",
        fallback: "",
        example: "john@acme.com",
    },
    TokenDef {
        token: "contact.phone",
        label: "Phone",
        group: "Contact",
        fallback: "",
        example: "+1 305 555 0100",
    },
    TokenDef {
        token: "contact.company",
        label: "Company",
        group: "Contact",
        fallback: "",
        example: "Acme Ltd",
    },
    TokenDef {
        token: "contact.job_title",
        label: "Job title",
        group: "Contact",
        fallback: "",
        example: "Operations Manager",
    },
    TokenDef {
        token: "city",
        label: "City (from the contact's city tag)",
        group: "Contact",
        fallback: "local",
        example: "Palm Bay",
    },
    // ── Business: the ONE record per workspace ─────────────────────────────────────────────────
    TokenDef {
        token: "business.name",
        label: "Business name",
        group: "Business Profile",
        fallback: "",
        example: "Giraudy Capital",
    },
    TokenDef {
        token: "business.legal_name",
        label: "Legal name",
        group: "Business Profile",
        fallback: "",
        example: "Giraudy Capital LLC",
    },
    TokenDef {
        token: "business.address",
        label: "Full address (one line)",
        group: "Business Profile",
        fallback: "",
        example: "1 Brickell Ave, Miami, FL 33131",
    },
    TokenDef {
        token: "business.address_line1",
        label: "Address line 1",
        group: "Business Profile",
        fallback: "",
        example: "1 Brickell Ave",
    },
    TokenDef {
        token: "business.address_line2",
        label: "Address line 2",
        group: "Business Profile",
        fallback: "",
        example: "Suite 1200",
    },
    TokenDef {
        token: "business.city",
        label: "City",
        group: "Business Profile",
        fallback: "",
        example: "Miami",
    },
    TokenDef {
        token: "business.region",
        label: "State / region",
        group: "Business Profile",
        fallback: "",
        example: "FL",
    },
    TokenDef {
        token: "business.postal_code",
        label: "Postal code",
        group: "Business Profile",
        fallback: "",
        example: "33131",
    },
    TokenDef {
        token: "business.country",
        label: "Country",
        group: "Business Profile",
        fallback: "",
        example: "United States",
    },
    TokenDef {
        token: "business.phone",
        label: "Business phone",
        group: "Business Profile",
        fallback: "",
        example: "+1 305 555 0100",
    },
    TokenDef {
        token: "business.website",
        label: "Website",
        group: "Business Profile",
        fallback: "",
        example: "https://example.com",
    },
    TokenDef {
        token: "business.support_email",
        label: "Support email",
        group: "Business Profile",
        fallback: "",
        example: "support@example.com",
    },
    TokenDef {
        token: "business.logo",
        label: "Logo (image)",
        group: "Branding logo",
        fallback: "",
        example: "https://example.com/logo.png",
    },
    TokenDef {
        token: "business.logo_url",
        label: "Logo address (the same image)",
        group: "Branding logo",
        fallback: "",
        example: "https://example.com/logo.png",
    },
    TokenDef {
        token: "business.calendar_link",
        label: "Calendar link",
        group: "Business Profile",
        fallback: "",
        example: "https://cal.com/example",
    },
    // The calendar a message links to (kanban t_1064fdee, Card 19). Filled at send time from the
    // calendar ID an automation names, so renaming the calendar keeps the link right.
    TokenDef {
        token: "calendar.name",
        label: "Calendar name (the one this message links to)",
        group: "Booking calendar",
        fallback: "",
        example: "Discovery call",
    },
    TokenDef {
        token: "calendar.link",
        label: "Calendar booking link",
        group: "Booking calendar",
        fallback: "",
        example: "https://booking.coreswiftcrm.com/book/discovery-call",
    },
    TokenDef {
        token: "business.review_link",
        label: "Review link",
        group: "Business Profile",
        fallback: "",
        example: "https://g.page/r/example",
    },
    // The referral vocabulary (kanban t_7b2f3629). `contact.referral_link` is the customer's OWN
    // personal link (filled per recipient at send time); `referral_reward` is the reward sentence
    // and is filled ONLY in the referral step of an automation — never in a review message.
    TokenDef {
        token: "contact.referral_link",
        label: "Personal referral link",
        group: "Referrals",
        fallback: "",
        example: "https://app.coreswiftcrm.com/r/AbCdEfGh",
    },
    TokenDef {
        token: "referral_reward",
        label: "Referral reward sentence",
        group: "Referrals",
        fallback: "",
        example: "As a thank you, when the person you refer books you earn: Spring Rewards.",
    },
    TokenDef {
        token: "business.facebook",
        label: "Facebook",
        group: "Business Profile",
        fallback: "",
        example: "https://facebook.com/example",
    },
    TokenDef {
        token: "business.instagram",
        label: "Instagram",
        group: "Business Profile",
        fallback: "",
        example: "https://instagram.com/example",
    },
    TokenDef {
        token: "business.linkedin",
        label: "LinkedIn",
        group: "Business Profile",
        fallback: "",
        example: "https://linkedin.com/company/example",
    },
    TokenDef {
        token: "business.x",
        label: "X / Twitter",
        group: "Business Profile",
        fallback: "",
        example: "https://x.com/example",
    },
    TokenDef {
        token: "business.youtube",
        label: "YouTube",
        group: "Business Profile",
        fallback: "",
        example: "https://youtube.com/@example",
    },
    TokenDef {
        token: "business.tiktok",
        label: "TikTok",
        group: "Business Profile",
        fallback: "",
        example: "https://tiktok.com/@example",
    },
    TokenDef {
        token: "business.google_business",
        label: "Google Business profile",
        group: "Business Profile",
        fallback: "",
        example: "https://g.page/r/example",
    },
    // ── Sender: who the message is FROM (also Business Profile) ────────────────────────────────
    TokenDef {
        token: "sender.name",
        label: "Sender name",
        group: "Business Profile",
        fallback: "",
        example: "David Giraudy",
    },
    TokenDef {
        token: "sender.title",
        label: "Sender title",
        group: "Business Profile",
        fallback: "",
        example: "Managing Partner",
    },
    // ── Audience: the list a broadcast is going to, and the publication it belongs to ───────────
    TokenDef {
        token: "list.name",
        label: "List name",
        group: "Audience",
        fallback: "",
        example: "Boca Raton",
    },
    TokenDef {
        token: "publication",
        label: "Publication name",
        group: "Audience",
        fallback: "",
        example: "Boca Luxe Ledger",
    },
    // ── Object: the thing being talked about, supplied by the sending surface ──────────────────
    TokenDef {
        token: "object.name",
        label: "Item name",
        group: "The record",
        fallback: "",
        example: "Starter plan",
    },
    TokenDef {
        token: "object.reference",
        label: "Reference",
        group: "The record",
        fallback: "",
        example: "ORD-1042",
    },
    TokenDef {
        token: "object.amount",
        label: "Amount",
        group: "The record",
        fallback: "",
        example: "$49.00",
    },
    TokenDef {
        token: "object.link",
        label: "Link",
        group: "The record",
        fallback: "",
        example: "https://example.com/item",
    },
    // ── Platform ───────────────────────────────────────────────────────────────────────────────
    TokenDef {
        token: "app.name",
        label: "Platform name",
        group: "Platform",
        fallback: "CoreSwift CRM",
        example: "CoreSwift CRM",
    },
    TokenDef {
        token: "app.url",
        label: "Platform address",
        group: "Platform",
        fallback: "https://app.coreswiftcrm.com",
        example: "https://app.coreswiftcrm.com",
    },
    // ── Sponsorship (kanban t_a3ccbad0, Card 16) ───────────────────────────────────────────────
    // One sponsorship record per sponsor, city and placement. NOTHING here has a default: a sponsor
    // named in the wrong city, or with no end date, must HOLD the message rather than send a guess
    // (the sponsorship sender refuses a message with a blank one of these).
    TokenDef {
        token: "sponsorship.city",
        label: "Sponsor city",
        group: "Sponsorship",
        fallback: "",
        example: "Boca Raton",
    },
    TokenDef {
        token: "sponsorship.placement",
        label: "Placement",
        group: "Sponsorship",
        fallback: "",
        example: "Email — TOP",
    },
    TokenDef {
        token: "sponsorship.start_date",
        label: "Sponsorship start date",
        group: "Sponsorship",
        fallback: "",
        example: "January 3, 2027",
    },
    TokenDef {
        token: "sponsorship.end_date",
        label: "Sponsorship end date (last booked slot)",
        group: "Sponsorship",
        fallback: "",
        example: "February 28, 2027",
    },
    TokenDef {
        token: "sponsorship.rebook_link",
        label: "Rebook link (opens this city's calendar on this placement)",
        group: "Sponsorship",
        fallback: "",
        example:
            "https://booking.coreswiftcrm.com/book/br-sponsor-signup?placement=Sponsored%20Post",
    },
];

/// Every catalogue token name, for the "is this token known" test.
pub fn known_tokens() -> Vec<&'static str> {
    CATALOG.iter().map(|t| t.token).collect()
}

/// The legacy bare names the platform's own templates have always used (`{{name}}`, `{{brand_name}}`…).
///
/// These are NOT in the catalogue (the editor offers the dotted vocabulary) but they must keep
/// rendering: `email_templates`, campaigns and the platform's transactional mail all use them, and a
/// rename would turn a working message into literal braces.
pub const LEGACY: &[&str] = &[
    "name",
    "first_name",
    "last_name",
    "email",
    "company",
    "account_name",
    "brand_name",
    "logo_url",
    "app_name",
    "app_url",
    "plan_name",
    "plan_cost",
    "link",
    "new_email",
];

/// Placeholders that must never be silently emptied: a credential token that cannot be filled is a
/// REFUSED send (see `automation::actions`), not a cosmetic gap.
fn is_credential_token(key: &str) -> bool {
    matches!(key, "password" | "token")
}

/// Is `key` a token this module promises to fill?
pub fn is_known(key: &str) -> bool {
    key.starts_with("contact.")
        || key.starts_with("business.")
        || key.starts_with("sender.")
        || key.starts_with("object.")
        || key.starts_with("app.")
        // The sponsorship record a reminder is about (kanban t_a3ccbad0, Card 16): city, placement,
        // start date, end date, rebook link. Supplied by the sponsorship sender from the record.
        || key.starts_with("sponsorship.")
        // The audience's own names (kanban t_198daf74): one Publisher signature prints the city
        // publication name per list. Supplied by the broadcast surface, never by the database.
        || key.starts_with("list.")
        || key == "publication"
        // The contact's city, read off the city tag (kanban t_748ba6be). The bare name is the one the
        // campaign drafts type; `contact.city` is the same value in the dotted vocabulary.
        || key == "city"
        || LEGACY.contains(&key)
}

/// The plain-text value of a token for one send.
pub struct Vars {
    map: serde_json::Map<String, Value>,
}

impl Vars {
    pub fn new() -> Self {
        Vars {
            map: serde_json::Map::new(),
        }
    }

    pub fn set(mut self, key: &str, value: impl Into<String>) -> Self {
        self.map.insert(key.to_string(), json!(value.into()));
        self
    }

    pub fn set_if_empty(mut self, key: &str, value: impl Into<String>) -> Self {
        if !self.has(key) {
            self.map.insert(key.to_string(), json!(value.into()));
        }
        self
    }

    pub fn has(&self, key: &str) -> bool {
        self.map
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.map.clone())
    }

    pub fn from_value(v: &Value) -> Self {
        Vars {
            map: v.as_object().cloned().unwrap_or_default(),
        }
    }

    /// Add (or replace) the `contact.*` and legacy contact names. Used by the broadcast and campaign
    /// paths, which build the business/platform half ONCE and then patch one recipient at a time.
    pub fn with_contact(mut self, c: &ContactVars) -> Self {
        let full = c.full_name();
        let first = if c.first_name.trim().is_empty() {
            "there".to_string()
        } else {
            c.first_name.trim().to_string()
        };
        let full_display = if full.is_empty() {
            first.clone()
        } else {
            full.clone()
        };
        self.map.insert("name".into(), json!(full_display));
        self.map.insert("first_name".into(), json!(first));
        self.map
            .insert("last_name".into(), json!(c.last_name.trim()));
        self.map.insert("email".into(), json!(c.email.trim()));
        self.map.insert("company".into(), json!(c.company.trim()));
        self.map.insert("contact.first_name".into(), json!(first));
        self.map
            .insert("contact.last_name".into(), json!(c.last_name.trim()));
        self.map
            .insert("contact.full_name".into(), json!(full_display));
        self.map
            .insert("contact.email".into(), json!(c.email.trim()));
        self.map
            .insert("contact.phone".into(), json!(c.phone.trim()));
        self.map
            .insert("contact.company".into(), json!(c.company.trim()));
        self.map
            .insert("contact.job_title".into(), json!(c.job_title.trim()));
        // `{{city}}` — the contact's own city. A city TAG outranks the contact's City field; a
        // contact with neither leaves the key alone, so the list/publication fallback that
        // `build_vars` already put there (or the catalogue's "local") stays in place.
        let city = if !c.city_tag.trim().is_empty() {
            c.city_tag.trim()
        } else {
            c.city.trim()
        };
        if !city.is_empty() {
            self.map.insert("city".into(), json!(city));
            self.map.insert("contact.city".into(), json!(city));
        }
        self
    }
}

impl Default for Vars {
    fn default() -> Self {
        Self::new()
    }
}

/// Every `{{token}}`-shaped name in one piece of text, in order, without duplicates.
///
/// The same shape [`render`] treats as a token: a trimmed, non-empty, name-shaped key (letters,
/// digits, `_` and `.`) inside a `{{ … }}` pair. Used by the activation gate to refuse a sequence
/// whose stored steps still name a field this module cannot fill, before the first message leaves.
pub fn tokens_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
            let start = i + 2;
            let mut j = start;
            while j < chars.len() && chars[j] != '{' && chars[j] != '}' && j - start < 96 {
                j += 1;
            }
            let closes = chars.get(j) == Some(&'}') && chars.get(j + 1) == Some(&'}');
            if closes {
                let key: String = chars[start..j].iter().collect();
                let key = key.trim().to_string();
                let name_shaped = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                if name_shaped {
                    if !out.contains(&key) {
                        out.push(key);
                    }
                    i = j + 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Render `text`, substituting `{{token}}`.
///
/// Returns the rendered text and the tokens that could NOT be filled:
/// * a catalogue token with no value → its fallback (e.g. `contact.first_name` → `there`);
/// * any other `{{name}}`-shaped token → empty, reported;
/// * `{{password}}` / `{{token}}` → LEFT IN PLACE and reported, so the caller's credential refusal
///   still sees exactly what the author typed (see `automation::actions::exec_send_email`).
pub fn render(text: &str, vars: &Value) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut unresolved: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
            let start = i + 2;
            let mut j = start;
            while j < chars.len() && chars[j] != '{' && chars[j] != '}' && j - start < 96 {
                j += 1;
            }
            let closes = chars.get(j) == Some(&'}') && chars.get(j + 1) == Some(&'}');
            if closes {
                let key: String = chars[start..j].iter().collect();
                let key = key.trim();
                let name_shaped = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                if name_shaped {
                    let value = vars
                        .get(key)
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|v| !v.trim().is_empty());
                    match value {
                        Some(v) => {
                            out.push_str(&v);
                        }
                        None => {
                            if is_credential_token(key) {
                                // Leave the placeholder intact: the caller refuses the send.
                                out.push_str("{{");
                                out.push_str(key);
                                out.push_str("}}");
                            } else {
                                out.push_str(fallback_for(key));
                            }
                            unresolved.push(key.to_string());
                        }
                    }
                    i = j + 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    unresolved.sort();
    unresolved.dedup();
    (out, unresolved)
}

/// The text a token renders when its value is empty: the catalogue's own fallback.
fn fallback_for(key: &str) -> &'static str {
    CATALOG
        .iter()
        .find(|t| t.token == key)
        .map(|t| t.fallback)
        .unwrap_or("")
}

/// The tokens this message asks for that would print BLANK or a raw field name (kanban t_a3ccbad0,
/// Card 16).
///
/// One predicate, used before a message leaves: a `sponsorship.*` field with no value (nothing about
/// a sponsorship may be guessed), or any other token whose catalogue fallback is empty and has no
/// value — i.e. the render would leave a hole or the literal `{{name}}` in the copy. A token with a
/// written fallback (`contact.first_name` → `there`) is not blank; it is deliberately worded.
pub fn blank_tokens(text: &str, vars: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in tokens_in(text) {
        let filled = vars
            .get(key.as_str())
            .and_then(|v| v.as_str())
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if filled {
            continue;
        }
        let required = key.starts_with("sponsorship.") || fallback_for(&key).trim().is_empty();
        if required && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// Strip the tags a mail client refuses anyway, and escape HTML so a contact cannot inject an element.
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Render for an HTML body: the same substitution, with every value HTML-escaped.
///
/// A signature is authored by the workspace, but a CONTACT's name is not — `{{contact.first_name}}`
/// must never be able to open a tag inside a message body.
pub fn render_html(text: &str, vars: &Value) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut unresolved: Vec<String> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
            let start = i + 2;
            let mut j = start;
            while j < chars.len() && chars[j] != '{' && chars[j] != '}' && j - start < 96 {
                j += 1;
            }
            let closes = chars.get(j) == Some(&'}') && chars.get(j + 1) == Some(&'}');
            if closes {
                let key: String = chars[start..j].iter().collect();
                let key = key.trim();
                let name_shaped = !key.is_empty()
                    && key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                if name_shaped {
                    let value = vars
                        .get(key)
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|v| !v.trim().is_empty());
                    match value {
                        Some(v) => out.push_str(&escape_html(&v)),
                        None => {
                            if is_credential_token(key) {
                                out.push_str("{{");
                                out.push_str(key);
                                out.push_str("}}");
                            } else {
                                out.push_str(&escape_html(fallback_for(key)));
                            }
                            unresolved.push(key.to_string());
                        }
                    }
                    i = j + 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    unresolved.sort();
    unresolved.dedup();
    (out, unresolved)
}

/// Every token that appears in `text` and could not be filled — used by the editors' preview and by
/// the send paths' warnings.
pub fn leftover(text: &str, vars: &Value) -> Vec<String> {
    render(text, vars).1
}

// ── Building the vars for one send ──────────────────────────────────────────────────────────────

/// A contact, as the tokens read it.
#[derive(Debug, Clone, Default)]
pub struct ContactVars {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub phone: String,
    pub company: String,
    pub job_title: String,
    /// The city the contact's city TAG names (`Palm Bay - Sponsor` → `Palm Bay`), read from the
    /// workspace's city vocabulary. Empty when the contact carries no city tag.
    pub city_tag: String,
    /// The contact's own City field on the contact record (the fallback after the tag).
    pub city: String,
}

impl ContactVars {
    /// Read one contact, tenant-scoped (another account's id reads as "no contact").
    pub async fn load(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> Option<Self> {
        use sqlx::Row;
        let row = sqlx::query(
            "SELECT first_name, last_name, email, phone, company, job_title, city \
               FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()?;
        let s = |k: &str| {
            row.try_get::<Option<String>, _>(k)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        let city_tag = city_from_contact_tags(db, tenant_id, contact_id).await;
        Some(ContactVars {
            first_name: s("first_name"),
            last_name: s("last_name"),
            email: s("email"),
            phone: s("phone"),
            company: s("company"),
            job_title: s("job_title"),
            city_tag,
            city: s("city"),
        })
    }

    /// Read the contact an address belongs to, so an inbox message can greet its recipient by
    /// token rather than the author typing a name. A tenant can hold the same address twice; the
    /// most recently updated row wins, deterministically.
    pub async fn load_by_email(db: &PgPool, tenant_id: Uuid, email: &str) -> Option<Self> {
        use sqlx::Row;
        let email = email.trim();
        if email.is_empty() {
            return None;
        }
        let row = sqlx::query(
            "SELECT id, first_name, last_name, email, phone, company, job_title, city
               FROM contacts
              WHERE tenant_id = $1 AND lower(email) = lower($2)
              ORDER BY updated_at DESC
              LIMIT 1",
        )
        .bind(tenant_id)
        .bind(email)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()?;
        let s = |k: &str| {
            row.try_get::<Option<String>, _>(k)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        let city_tag = match row.try_get::<Uuid, _>("id") {
            Ok(cid) => city_from_contact_tags(db, tenant_id, cid).await,
            Err(_) => String::new(),
        };
        Some(ContactVars {
            first_name: s("first_name"),
            last_name: s("last_name"),
            email: s("email"),
            phone: s("phone"),
            company: s("company"),
            job_title: s("job_title"),
            city_tag,
            city: s("city"),
        })
    }

    pub fn full_name(&self) -> String {
        format!("{} {}", self.first_name.trim(), self.last_name.trim())
            .trim()
            .to_string()
    }
}

// ── The city vocabulary: which tag names a city, and what to print when there is none ────────────
//
// David, 2026-12-26 (kanban t_748ba6be): *"automations need not be city-specific copies. Use the
// city tag as a merge field where relevant: contact tagged Palm Bay + business/sponsor, merge
// renders Palm Bay."*
//
// The vocabulary IS the workspace's own newsletter publications (`newsletter_public_lists`): one row
// per city, holding the city name, its publication name and its city tag code (`pb-zh-newsletter`).
// Nothing about a city is hard-coded here, so a workspace with no city publications gets no city
// tags — and `{{city}}` simply falls through to its fallbacks.
//
// A contact's city, in order (first hit wins):
//   1. the city TAG on the contact — the tag name itself (`Palm Bay`), a `<City> - …` tag
//      (`Palm Bay - Sponsor`, `Apopka - Newsletter`), the city's code tag (`pb-zh-newsletter`,
//      `sp-biz-zh-interested`), the publication name (`Palm Bay Pulse`), or a tag filed under the
//      city's own tag category. SEVERAL city tags: the most recently assigned one wins.
//   2. the contact's own City field.
//   3. the list / publication the message is going to (`Palm Bay - Subscribers` → Palm Bay).
//   4. nothing — `render` prints the catalogue fallback `local` and reports `city` unresolved.

/// One city publication, as the token reads it.
#[derive(Debug, Clone)]
pub struct CityRow {
    pub city: String,
    /// The short code in the city's newsletter tag (`pb` for `pb-zh-newsletter`).
    pub code: String,
    pub publication: String,
    pub tag_name: String,
}

/// The tenant's city vocabulary, built from `newsletter_public_lists`.
#[derive(Debug, Clone, Default)]
pub struct CityVocab {
    rows: Vec<CityRow>,
}

impl CityVocab {
    pub fn new(mut rows: Vec<CityRow>) -> Self {
        rows.sort_by(|a, b| a.city.to_lowercase().cmp(&b.city.to_lowercase()));
        CityVocab { rows }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn norm(s: &str) -> String {
        s.trim().to_lowercase()
    }

    /// Which city does this tag name? `category` is the tag's own category, when it has one.
    pub fn city_for_tag(&self, tag: &str, category: &str) -> Option<String> {
        let n = Self::norm(tag);
        if n.is_empty() {
            return None;
        }
        let c = Self::norm(category);
        // Exact matches first: the city itself, its code, its newsletter tag, its publication, or a
        // tag filed under the city's own category.
        for r in &self.rows {
            if n == Self::norm(&r.city)
                || n == Self::norm(&r.tag_name)
                || (!r.code.is_empty() && n == Self::norm(&r.code))
                || (!r.publication.is_empty() && n == Self::norm(&r.publication))
                || (!c.is_empty() && c == Self::norm(&r.city))
            {
                return Some(r.city.clone());
            }
        }
        // Then the combined shape: `Palm Bay - Sponsor`, `Palm Bay-Newsletter`, `pb-biz-zh-interested`.
        // The longest city name wins when two prefixes could match.
        let mut best: Option<&CityRow> = None;
        for r in &self.rows {
            let city = Self::norm(&r.city);
            let code = Self::norm(&r.code);
            let hit = n.starts_with(&format!("{city} - "))
                || n.starts_with(&format!("{city}-"))
                || (!code.is_empty()
                    && (n.starts_with(&format!("{code} - "))
                        || n.starts_with(&format!("{code}-"))));
            if hit {
                match best {
                    Some(b) if Self::norm(&b.city).len() >= city.len() => {}
                    _ => best = Some(r),
                }
            }
        }
        best.map(|r| r.city.clone())
    }

    /// Which city does an audience name (a list name, or a publication name) name?
    pub fn city_for_name(&self, name: &str) -> Option<String> {
        self.city_for_tag(name, "")
    }
}

/// The tenant's city vocabulary (one row per publication). Public since Card 16: the sponsorship
/// record names a city from the same vocabulary a message's `{{city}}` does, so the two can never
/// disagree about which cities exist.
pub async fn city_vocab(db: &PgPool, tenant_id: Uuid) -> CityVocab {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT city, tag_name, publication FROM newsletter_public_lists \
          WHERE tenant_id = $1 AND disabled_at IS NULL ORDER BY city",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    CityVocab::new(
        rows.into_iter()
            .map(|(city, tag_name, publication)| {
                let code = tag_name
                    .split('-')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                CityRow {
                    city,
                    code,
                    publication,
                    tag_name,
                }
            })
            .collect(),
    )
}

/// The city the contact's own tags name — newest city tag wins; empty when it carries none.
async fn city_from_contact_tags(db: &PgPool, tenant_id: Uuid, contact_id: Uuid) -> String {
    let vocab = city_vocab(db, tenant_id).await;
    if vocab.is_empty() {
        return String::new();
    }
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT t.name, c.name \
           FROM tag_assignments ta \
           JOIN tags t ON t.id = ta.tag_id AND t.tenant_id = ta.tenant_id \
           LEFT JOIN tag_categories c ON c.id = t.category_id AND c.tenant_id = t.tenant_id \
          WHERE ta.tenant_id = $1 AND ta.entity_type = 'contact' AND ta.entity_id = $2 \
          ORDER BY ta.assigned_at DESC, t.name ASC",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    for (tag, category) in rows {
        if let Some(city) = vocab.city_for_tag(&tag, category.as_deref().unwrap_or("")) {
            return city;
        }
    }
    String::new()
}

/// The city of the list/publication this send is going to, when the surface supplied one.
async fn city_from_audience(db: &PgPool, tenant_id: Uuid, extra: &Value) -> Option<String> {
    let vocab = city_vocab(db, tenant_id).await;
    if vocab.is_empty() {
        return None;
    }
    for key in ["list.name", "publication"] {
        if let Some(name) = extra.get(key).and_then(|v| v.as_str()) {
            if let Some(city) = vocab.city_for_name(name) {
                return Some(city);
            }
        }
    }
    None
}

/// The complete variable set for one send: Business Profile + contact + what the surface knows.
///
/// `extra` carries `object.*` values (and any surface-specific ones) as a flat string map; the
/// business and contact values are authoritative and are inserted AFTER the extras, so a caller
/// cannot override the business phone with a stale copy.
pub async fn build_vars(
    db: &PgPool,
    tenant_id: Uuid,
    contact: Option<&ContactVars>,
    extra: &Value,
) -> Vars {
    let bp = crate::business_profile::load(db, tenant_id).await;
    let mut vars = Vars::new();

    if let Some(obj) = extra.as_object() {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                vars.map.insert(k.clone(), json!(s));
            }
        }
    }

    // Business Profile is the ONE source of these. Its own `load` falls back to the workspace name
    // and the branding logo, so a workspace that has not filled the form in still renders.
    for (k, v) in bp.token_map() {
        vars.map.insert(k.to_string(), json!(v));
    }
    vars.map
        .insert("app.name".into(), json!(crate::email::APP_NAME));
    vars.map
        .insert("app.url".into(), json!(crate::email::APP_URL));

    // Legacy bare names + contact.* — one implementation, shared with the broadcast path.
    if let Some(c) = contact {
        vars = vars.with_contact(c);
    }

    // `{{city}}` — the contact's own city (tag first, then the contact's City field, both set by
    // `with_contact`) outranks everything. With neither, the city of the list/publication this send
    // is going to answers the token — the newsletter name ("Palm Bay - Subscribers" or "Palm Bay
    // Pulse"). With no city anywhere the key stays unset, so `render` prints the catalogue fallback
    // ("local") and reports it unresolved. `{{business.city}}` is deliberately NOT used here: it is
    // the workspace's own city, and a reader whose city is unknown must not be addressed as the
    // publisher's home town.
    if !vars.has("city") {
        if let Some(city) = city_from_audience(db, tenant_id, extra).await {
            vars.map.insert("city".to_string(), json!(city));
            vars.map.insert("contact.city".to_string(), json!(city));
        }
    }

    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Value {
        json!({
            "contact.first_name": "Ada",
            "business.phone": "+1 305 555 0100",
        })
    }

    #[test]
    fn a_dotted_token_is_filled_and_known() {
        assert!(is_known("contact.first_name"));
        let (out, unresolved) = render("Hi {{contact.first_name}}", &vars());
        assert_eq!(out, "Hi Ada");
        assert!(unresolved.is_empty());
    }

    #[test]
    fn an_unknown_token_renders_its_fallback_and_is_reported() {
        let (out, unresolved) = render("Phone {{business.phone}} / {{business.nope}}", &vars());
        assert_eq!(out, "Phone +1 305 555 0100 / ");
        assert_eq!(unresolved, vec!["business.nope".to_string()]);
    }

    #[test]
    fn the_catalogue_fallback_is_used_for_an_unfilled_first_name() {
        let (out, unresolved) = render("Hi {{contact.first_name}}", &json!({}));
        assert_eq!(out, "Hi there");
        assert_eq!(unresolved, vec!["contact.first_name".to_string()]);
    }

    #[test]
    fn a_credential_placeholder_is_left_intact_for_the_refusal() {
        let (out, unresolved) = render("Your {{password}}", &json!({}));
        assert_eq!(out, "Your {{password}}");
        assert!(unresolved.contains(&"password".to_string()));
    }

    #[test]
    fn html_values_are_escaped() {
        let (out, _) = render_html(
            "Hi {{contact.first_name}}",
            &json!({"contact.first_name": "<b>Ada</b>"}),
        );
        assert_eq!(out, "Hi &lt;b&gt;Ada&lt;/b&gt;");
    }

    #[test]
    fn css_braces_are_not_tokens() {
        let (out, unresolved) = render("a {color: red} b", &json!({}));
        assert_eq!(out, "a {color: red} b");
        assert!(unresolved.is_empty());
    }

    #[test]
    fn the_catalogue_has_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for t in CATALOG {
            assert!(seen.insert(t.token), "duplicate token {}", t.token);
        }
    }

    // ── `{{city}}` from the city tag (kanban t_748ba6be) ──────────────────────────────────────

    fn vocab() -> CityVocab {
        CityVocab::new(vec![
            CityRow {
                city: "Apopka".into(),
                code: "ap".into(),
                publication: "Rooted in Apopka".into(),
                tag_name: "ap-zh-newsletter".into(),
            },
            CityRow {
                city: "Palm Bay".into(),
                code: "pb".into(),
                publication: "Palm Bay Pulse".into(),
                tag_name: "pb-zh-newsletter".into(),
            },
            CityRow {
                city: "St. Petersburg".into(),
                code: "sp".into(),
                publication: "Bay Breeze Bulletin".into(),
                tag_name: "sp-zh-newsletter".into(),
            },
        ])
    }

    #[test]
    fn the_city_token_is_known_and_prints_local_when_unfilled() {
        assert!(is_known("city"));
        assert!(is_known("contact.city"));
        let (out, unresolved) = render("You're in — {{city}} news arrives Monday", &json!({}));
        assert_eq!(out, "You're in — local news arrives Monday");
        assert_eq!(unresolved, vec!["city".to_string()]);
    }

    #[test]
    fn a_city_tag_names_its_city() {
        let v = vocab();
        assert_eq!(v.city_for_tag("Palm Bay", "").as_deref(), Some("Palm Bay"));
        assert_eq!(
            v.city_for_tag("Palm Bay - Sponsor", "").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(
            v.city_for_tag("pb-zh-newsletter", "").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(
            v.city_for_tag("pb-biz-zh-interested", "").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(
            v.city_for_tag("PB - Sponsor", "").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(
            v.city_for_tag("Apopka - Newsletter", "").as_deref(),
            Some("Apopka")
        );
        assert_eq!(
            v.city_for_tag("sp-biz-zh-interested", "").as_deref(),
            Some("St. Petersburg")
        );
        // A tag filed under the city's own category, whatever its name.
        assert_eq!(
            v.city_for_tag("Sponsor 2026", "Palm Bay").as_deref(),
            Some("Palm Bay")
        );
        // Not city tags.
        assert_eq!(v.city_for_tag("warm", "Lifecycle"), None);
        assert_eq!(v.city_for_tag("source:multidirectory", "Source"), None);
        assert_eq!(v.city_for_tag("application", ""), None);
    }

    #[test]
    fn an_audience_name_names_its_city() {
        let v = vocab();
        assert_eq!(
            v.city_for_name("Palm Bay - Subscribers").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(
            v.city_for_name("Palm Bay Pulse").as_deref(),
            Some("Palm Bay")
        );
        assert_eq!(v.city_for_name("All Prospects"), None);
    }

    #[test]
    fn a_contact_city_tag_outranks_its_city_field_and_renders() {
        let c = ContactVars {
            first_name: "Probe".into(),
            city_tag: "Palm Bay".into(),
            city: "Apopka".into(),
            ..Default::default()
        };
        let vars = Vars::new().with_contact(&c).to_value();
        let (out, unresolved) = render("You're in — {{city}} news arrives Monday", &vars);
        assert_eq!(out, "You're in — Palm Bay news arrives Monday");
        assert!(unresolved.is_empty());
        // The dotted spelling reads the same value.
        let (out2, _) = render("{{contact.city}}", &vars);
        assert_eq!(out2, "Palm Bay");
    }

    #[test]
    fn the_contact_city_field_answers_when_no_city_tag_does() {
        let c = ContactVars {
            city_tag: String::new(),
            city: "Apopka".into(),
            ..Default::default()
        };
        let vars = Vars::new().with_contact(&c).to_value();
        let (out, _) = render("in {{city}}", &vars);
        assert_eq!(out, "in Apopka");
    }

    #[test]
    fn a_contact_with_neither_keeps_the_audience_city_the_base_set() {
        // The broadcast path builds the base (contact None) from the list, then patches the contact.
        let base = Vars::new()
            .set("city", "Palm Bay")
            .set("contact.city", "Palm Bay")
            .to_value();
        let c = ContactVars {
            city_tag: String::new(),
            city: String::new(),
            ..Default::default()
        };
        let vars = Vars::from_value(&base).with_contact(&c).to_value();
        let (out, unresolved) = render("the {{city}} newsletter", &vars);
        assert_eq!(out, "the Palm Bay newsletter");
        assert!(unresolved.is_empty());
    }
}
