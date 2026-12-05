//! `branding` — ONE brand store per workspace, and the ONE set of rules for reading it.
//!
//! David 2026-11-30: *"everywhere that the tenant needs to put their branding should all be on one
//! page so they don't have to go all over the software figuring out what to do"* — because before
//! this, a workspace's brand lived in six places and every surface read a different one, so a logo
//! set on the email tab left the client portal login blank.
//!
//! # The canonical store (decided, not drifted into)
//!
//! `tenants` columns, and nothing else writable:
//!
//! | field               | column                       |
//! |---------------------|------------------------------|
//! | business name       | `tenants.branding_name`      |
//! | logo (bytes keyed)  | `tenants.logo_url`           |
//! | accent colour       | `tenants.accent_color`       |
//! | support/portal name | `tenants.brand_support_name` |
//! | email "from" name   | `tenants.brand_email_from`   |
//!
//! WHY the columns won: `tenants` is the row every consumer already loads (the mailer, the booking
//! page, the portal host lookup), it is already exported and backed up, and a typed column can hold
//! a rule a blob cannot (`accent_color` is `varchar(7)`, so a free-text colour is unstorable). The
//! duplicates were MIGRATED into it and the writable copy deleted
//! (`migrations/234_branding_one_store.sql`): `settings -> 'email_branding'` no longer exists on any
//! row, so a reader that was missed shows the un-branded fallback — visible — instead of quietly
//! disagreeing with the page.
//!
//! Two things keep their own store and are EDITED on the branding page rather than copied into it:
//! the signature block (`tenant_email_signatures`, one row per workspace) and the portal address
//! (`portal_hosts`, one row per workspace, which also drives the nginx vhost).
//!
//! # Two readings, named so a caller cannot pick the wrong one by accident
//!
//! * [`load`] — "is this workspace branded, and with what". `None` when it has set nothing, which is
//!   what keeps the mail header additive for the many workspaces that never touched it.
//! * [`identity`] — the identity a CLIENT-FACING page paints. Never `None`: the workspace's own name
//!   and the default colour stand in, so a portal is never headerless and never somebody else's.

pub mod palette;

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// The `tenants.settings` key the brand document USED to live under. Kept only so the old write path
/// can refuse it loudly instead of silently swallowing a panel that still posts it.
pub const SETTINGS_KEY: &str = "email_branding";

/// The longest brand name accepted. Long enough for a legal name, short enough that it cannot be
/// used as a header-injection or layout-breaking payload.
pub const MAX_BRAND_NAME: usize = 60;

/// The longest support name / email from-name accepted.
pub const MAX_DISPLAY_NAME: usize = 80;

/// The rule colour used when the tenant set a name/logo but no colour of their own.
pub const DEFAULT_BRAND_COLOR: &str = "#4f46e5";

/// One tenant's branding, as stored in the canonical columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branding {
    /// The display name to print above the message. Empty = not set.
    pub brand_name: String,
    /// `#rgb` / `#rrggbb` / `#rrggbbaa`, or empty for [`DEFAULT_BRAND_COLOR`].
    pub brand_color: String,
    /// Where the logo is served from, as stored. Written by the logo endpoints only.
    pub logo_url: String,
    /// What the desk/portal answers as. Empty = fall back to the business name.
    pub support_name: String,
    /// The friendly name on outbound mail. Empty = fall back to the business name.
    pub email_from: String,
}

impl Branding {
    /// Read a stored `email_branding` document. Kept for the unit tests that pin the legacy shape;
    /// [`load`] is what production reads (the columns).
    pub fn from_value(v: &Value) -> Option<Branding> {
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let b = Branding {
            brand_name: s("brand_name").chars().take(MAX_BRAND_NAME).collect(),
            brand_color: s("brand_color"),
            logo_url: s("logo_url"),
            support_name: s("support_name"),
            email_from: s("email_from"),
        };
        if b.brand_name.is_empty() && b.logo_url.is_empty() {
            return None;
        }
        Some(b)
    }

    /// True when nothing is configured, so a caller need not test five fields.
    pub fn is_blank(&self) -> bool {
        self.brand_name.is_empty()
            && self.logo_url.is_empty()
            && self.support_name.is_empty()
            && self.email_from.is_empty()
    }

    /// The name a client-facing surface prints: the support name ("SwiftSoftware Support") when the
    /// workspace chose one, else the business name.
    pub fn display_name(&self) -> &str {
        if !self.support_name.is_empty() {
            &self.support_name
        } else {
            &self.brand_name
        }
    }

    /// The colour to actually paint with: the tenant's when it is a well-formed hex colour, else the
    /// default. Re-checked at RENDER time as well as at write time — a value written straight into
    /// the row (a migration, a psql session) must not be able to inject into a `style` attribute.
    pub fn effective_color(&self) -> &str {
        if is_hex_color(&self.brand_color) {
            &self.brand_color
        } else {
            DEFAULT_BRAND_COLOR
        }
    }

    /// The logo's absolute URL for a mail client, or `None` when there is no logo.
    ///
    /// A mail client resolves nothing relative to the app, so the path stored by the console
    /// (`/api/branding/logo/<id>?v=<n>`) is prefixed with the app origin. A stored absolute URL is
    /// passed through untouched.
    pub fn resolve_logo_url(&self, origin: &str) -> Option<String> {
        if self.logo_url.is_empty() {
            return None;
        }
        if self.logo_url.starts_with("http://") || self.logo_url.starts_with("https://") {
            Some(self.logo_url.clone())
        } else {
            Some(format!("{origin}{}", self.logo_url))
        }
    }

    /// The header block that opens every rendered HTML mail, or `""` for a tenant with no branding.
    ///
    /// Inline styles only, no external assets, no `<style>` block: mail clients strip or ignore all
    /// three. `alt` carries the brand name so a blocked image still says whose mail this is.
    pub fn header_html(&self, logo_absolute: Option<&str>) -> String {
        let color = self.effective_color();
        let name = escape_html(self.display_name());
        let inner = match logo_absolute {
            Some(url) => format!(
                "<img src=\"{}\" alt=\"{}\" style=\"max-height:56px;max-width:240px;display:inline-block\">",
                escape_html(url),
                name
            ),
            None => {
                if name.is_empty() {
                    return String::new();
                }
                format!(
                    "<span style=\"font:700 20px/1.3 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#111827\">{}</span>",
                    name
                )
            }
        };
        format!(
            "<div style=\"text-align:center;padding:18px 0 6px\">{inner}</div>\
             <div style=\"border-top:3px solid {color};margin:0 0 18px\"></div>"
        )
    }

    /// The one-line header for the PLAIN-TEXT part: the brand name and nothing else (a text part
    /// cannot carry an image). `""` when no brand name is set.
    pub fn text_header(&self) -> String {
        let name = self.display_name();
        if name.is_empty() {
            String::new()
        } else {
            format!("{name}\n\n")
        }
    }
}

/// The identity a client-facing page paints. Always usable: the workspace's own name and the default
/// colour stand in, so a portal login is never headerless and never carries somebody else's brand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Business display name, falling back to the workspace name.
    pub name: String,
    /// The colour to paint, already validated (never a raw stored string).
    pub color: String,
    /// The workspace's own base/button colour from `tenants.primary_color` (validated hex, else the
    /// same fallback as `color`). This is the ONE colour the booking style system generates from.
    pub primary_color: String,
    /// The logo path/URL as stored, or empty. Callers resolve it for their own origin.
    pub logo_url: String,
    /// The support/portal name, falling back to the business name.
    pub support_name: String,
    /// The email "from" name, falling back to the business name.
    pub email_from: String,
    /// True when the workspace configured none of its own (so a page may say "default look").
    pub unbranded: bool,
}

/// The pieces [`load`] and [`identity`] both read, in one query.
struct Stored {
    branding_name: Option<String>,
    support_name: Option<String>,
    email_from: Option<String>,
    accent_color: Option<String>,
    primary_color: Option<String>,
    logo_url: Option<String>,
    name: String,
}

fn trimmed(v: Option<String>) -> String {
    v.map(|s| s.trim().to_string()).unwrap_or_default()
}

type StoredRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

async fn stored(pool: &PgPool, tenant_id: Uuid) -> Result<Option<Stored>, sqlx::Error> {
    let row: Option<StoredRow> = sqlx::query_as(
        "SELECT NULLIF(btrim(branding_name), ''), NULLIF(btrim(brand_support_name), ''), \
                NULLIF(btrim(brand_email_from), ''), \
                NULLIF(btrim(accent_color), ''), NULLIF(btrim(primary_color), ''), \
                NULLIF(btrim(logo_url), ''), name \
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(branding_name, support_name, email_from, accent_color, primary_color, logo_url, name)| {
            Stored {
                branding_name,
                support_name,
                email_from,
                accent_color,
                primary_color,
                logo_url,
                name,
            }
        },
    ))
}

/// Load this tenant's branding from the canonical columns. `None` when the row is unreadable or the
/// workspace has configured nothing.
///
/// A read failure is NOT fatal to a send: an email that cannot read its branding still goes out with
/// the app's own identity, exactly as every mail did before this module existed.
pub async fn load(pool: &PgPool, tenant_id: Uuid) -> Option<Branding> {
    let s = match stored(pool, tenant_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(
                tenant = %tenant_id,
                error = %e,
                "branding could not be read — using the app's own identity"
            );
            return None;
        }
    };
    let branding = Branding {
        brand_name: {
            // A workspace that has set a support name or a logo but never a brand name still HAS a
            // name of its own (`tenants.name`), and a message that renders "A quick reminder from "
            // with nothing after it has no sender at all. Measured live 2026-12-01: the operator's
            // workspace carries `brand_support_name` and no `branding_name`, so the review ask's
            // reminder went out with an empty {{brand_name}}. The client-facing identity already
            // resolves branding name -> support name -> the workspace's own name; the message
            // identity follows the same order.
            let chosen = trimmed(s.branding_name);
            let chosen = if chosen.is_empty() {
                s.name.trim().to_string()
            } else {
                chosen
            };
            chosen.chars().take(MAX_BRAND_NAME).collect()
        },
        brand_color: trimmed(s.accent_color),
        logo_url: trimmed(s.logo_url),
        support_name: trimmed(s.support_name)
            .chars()
            .take(MAX_DISPLAY_NAME)
            .collect(),
        email_from: trimmed(s.email_from)
            .chars()
            .take(MAX_DISPLAY_NAME)
            .collect(),
    };
    if branding.is_blank() {
        None
    } else {
        Some(branding)
    }
}

/// Does this workspace carry an identity the OPERATOR wrote by hand?
///
/// [`load`] fills `brand_name` from `tenants.name` so a message is never sent from nobody, which
/// makes every workspace look "branded". That derived name is not a brand: a customer who signed up
/// a minute ago never chose the words above their own first email, and the product's own
/// transactional mail must carry the PRODUCT's wordmark instead. This answers the narrower question
/// the mail renderer needs — has anyone written a brand name, uploaded a logo, or set a support name
/// or email from-name for this workspace? A read failure answers `true`, so a database hiccup keeps
/// whatever `load` returned and never changes a send because a query failed.
pub async fn has_own_identity(pool: &PgPool, tenant_id: Uuid) -> bool {
    let row: Result<Option<bool>, sqlx::Error> = sqlx::query_scalar(
        "SELECT (COALESCE(NULLIF(btrim(branding_name), ''), '') <> '' \
              OR COALESCE(NULLIF(btrim(logo_url), ''), '') <> '' \
              OR COALESCE(NULLIF(btrim(brand_support_name), ''), '') <> '' \
              OR COALESCE(NULLIF(btrim(brand_email_from), ''), '') <> '') \
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(pool)
    .await;
    match row {
        Ok(Some(v)) => v,
        _ => true,
    }
}

/// The identity a CLIENT-FACING page paints. Never `None`.
///
/// Name: branding name → support name → the workspace's own name. Colour: a chosen accent, else the
/// legacy primary colour, else [`DEFAULT_BRAND_COLOR`] (what every page shows today, so a workspace
/// that never picked a colour sees no change). A stored colour that is not a hex value is ignored
/// HERE as well as at write time: this string is interpolated into a stylesheet.
pub async fn identity(pool: &PgPool, tenant_id: Uuid) -> Identity {
    let fallback = Identity {
        name: String::new(),
        color: DEFAULT_BRAND_COLOR.to_string(),
        primary_color: DEFAULT_BRAND_COLOR.to_string(),
        logo_url: String::new(),
        support_name: String::new(),
        email_from: String::new(),
        unbranded: true,
    };
    let s = match stored(pool, tenant_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return fallback,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, error = %e, "branding could not be read for a page");
            return fallback;
        }
    };
    let branding_name = trimmed(s.branding_name);
    let support_name = trimmed(s.support_name);
    let email_from_stored = trimmed(s.email_from);
    let logo_url = trimmed(s.logo_url);
    let name = if !branding_name.is_empty() {
        branding_name.clone()
    } else if !support_name.is_empty() {
        support_name.clone()
    } else {
        s.name.trim().to_string()
    };
    // The colour: a chosen accent, then the legacy primary, then the default — and only a HEX value
    // can be painted, because this string is interpolated into a stylesheet.
    let primary_stored = trimmed(s.primary_color);
    let stored_color = [trimmed(s.accent_color), primary_stored.clone()]
        .into_iter()
        .find(|c| is_hex_color(c))
        .unwrap_or_else(|| DEFAULT_BRAND_COLOR.to_string());
    let unbranded = branding_name.is_empty()
        && logo_url.is_empty()
        && support_name.is_empty()
        && email_from_stored.is_empty();
    let email_from = if email_from_stored.is_empty() {
        name.clone()
    } else {
        email_from_stored
    };
    let primary_color = if is_hex_color(&primary_stored) {
        primary_stored.to_lowercase()
    } else {
        stored_color.clone()
    };
    Identity {
        name: name.clone(),
        color: stored_color,
        primary_color,
        logo_url,
        support_name: if support_name.is_empty() {
            name
        } else {
            support_name
        },
        email_from,
        unbranded,
    }
}

/// The ABSOLUTE address of a stored logo pointer, so any host can load it.
///
/// The console writes a root-relative path (`/api/branding/logo/<id>?v=<n>`). A booking page may be
/// served from a different host, and a vhost deliberately opens only the public paths it needs
/// (booking.swiftsoftware.net answers 404 for `/api/branding/logo/…`), so a relative pointer is a
/// broken image there. An already-absolute address passes through untouched.
pub fn absolute_logo(url: &str) -> String {
    let t = url.trim();
    if t.is_empty() {
        String::new()
    } else if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else if t.starts_with('/') {
        format!("{}{}", crate::email::APP_URL, t)
    } else {
        format!("{}/{}", crate::email::APP_URL, t)
    }
}

/// The branding object a PUBLIC booking page paints, for one calendar's theme.
///
/// ONE implementation, shared by the public endpoint and the MCP tools: the workspace's columns are
/// the default, the calendar's own `settings.theme` wins field by field, and the palette is generated
/// once by [`palette::resolve`] (so contrast rules are enforced in exactly one place). `None` when the
/// workspace row cannot be read at all, which the page treats as "use the default look".
pub async fn booking_branding(pool: &PgPool, tenant_id: Uuid, theme: &Value) -> Option<Value> {
    let row: Option<(Value, Value)> = sqlx::query_as(
        "SELECT jsonb_build_object(\
                 'name', coalesce(NULLIF(btrim(branding_name), ''), NULLIF(btrim(brand_support_name), ''), name),\
                 'primary', NULLIF(btrim(primary_color), ''),\
                 'accent', NULLIF(btrim(accent_color), ''),\
                 'logo_url', NULLIF(btrim(logo_url), '')\
             ),\
             COALESCE(brand_style, '{}'::jsonb)\
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let (mut b, workspace_style) = row?;
    let primary_column = b
        .get("primary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let style = palette::resolve(&style_spec(&primary_column, &workspace_style, theme));
    if let Some(o) = b.as_object_mut() {
        if let Some(logo) = theme
            .get("logo_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            o.insert("logo_url".into(), json!(logo));
        }
        // THE LOGO MUST BE LOADABLE FROM THE PAGE'S OWN HOST (measured live 2026-12-05). The console
        // stores a root-relative pointer, but a booking page is served from ANOTHER host whose vhost
        // opens only its own public API paths (booking.swiftsoftware.net proxies
        // /api/public/booking/ and answers 404 for everything else under /api/), so the <img> 404ed
        // and the owner's uploaded logo never appeared. The bytes are served anonymously by
        // GET /api/branding/logo/:id on the app origin, so the payload carries the ABSOLUTE address —
        // one fix for every booking surface (this host, the wildcard calendar host, a custom domain).
        if let Some(cur) = o
            .get("logo_url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty())
        {
            o.insert("logo_url".into(), json!(absolute_logo(&cur)));
        }
        o.insert(
            "primary".into(),
            style.get("primary").cloned().unwrap_or(Value::Null),
        );
        o.insert(
            "accent".into(),
            style.get("accent").cloned().unwrap_or(Value::Null),
        );
        // `color` is the flat key older pages read; it carries the generated highlight.
        o.insert(
            "color".into(),
            style.get("accent").cloned().unwrap_or(Value::Null),
        );
        o.insert("style".into(), style);
    }
    Some(b)
}

/// The style a booking page paints for ONE calendar.
///
/// The workspace's own choices are the default: `tenants.primary_color` is the ONE chosen colour and
/// `tenants.brand_style` holds the scheme model / gradient / pattern. A calendar that set any of them
/// in `settings.theme` wins FIELD BY FIELD, so one workspace can run two brands from two calendars
/// without a second store (`theme.brand` is the calendar's base colour, `theme.accent` an explicit
/// highlight, `theme.scheme` / `theme.gradient` / `theme.pattern` its treatments).
///
/// Only hex values reach the generator; anything else is ignored so a hand-edited row cannot paint.
pub fn style_spec(
    primary_column: &str,
    workspace_style: &Value,
    theme: &Value,
) -> palette::StyleSpec {
    let th = theme.as_object();
    let ws = workspace_style.as_object();
    let hex = |v: Option<&Value>| -> Option<String> {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| is_hex_color(s))
            .map(|s| s.to_lowercase())
    };
    let base = hex(th.and_then(|o| o.get("brand")))
        .or_else(|| {
            if is_hex_color(primary_column) {
                Some(primary_column.trim().to_lowercase())
            } else {
                None
            }
        })
        .unwrap_or_else(|| palette::DEFAULT_BASE.to_string());
    let scheme = th
        .and_then(|o| o.get("scheme"))
        .and_then(Value::as_str)
        .and_then(palette::Scheme::parse)
        .or_else(|| {
            ws.and_then(|o| o.get("scheme"))
                .and_then(Value::as_str)
                .and_then(palette::Scheme::parse)
        })
        .unwrap_or_default();
    let gradient = th
        .and_then(|o| o.get("gradient"))
        .and_then(Value::as_bool)
        .or_else(|| ws.and_then(|o| o.get("gradient")).and_then(Value::as_bool))
        .unwrap_or(false);
    let pattern = th
        .and_then(|o| o.get("pattern"))
        .and_then(Value::as_str)
        .and_then(palette::Pattern::parse)
        .or_else(|| {
            ws.and_then(|o| o.get("pattern"))
                .and_then(Value::as_str)
                .and_then(palette::Pattern::parse)
        })
        .unwrap_or_default();
    palette::StyleSpec {
        base,
        scheme,
        gradient,
        pattern,
        accent_override: hex(th.and_then(|o| o.get("accent"))),
        ink_override: hex(th.and_then(|o| o.get("ink"))),
        bg_override: hex(th.and_then(|o| o.get("bg"))),
    }
}

/// Validate a branding WRITE: the shape one screen posts to `PUT /api/account/branding`.
///
/// Refuses (with the reason) rather than silently storing something a renderer would have to defend
/// against: an over-long name, a name carrying control characters, or a colour that is not a
/// `#rrggbb` hex. An ABSENT field is fine — that is "leave this field alone".
pub fn validate_write(v: &Value) -> Result<(), String> {
    let obj = v
        .as_object()
        .ok_or_else(|| "Branding must be an object".to_string())?;
    for (key, label, max) in [
        ("brand_name", "Business display name", MAX_BRAND_NAME),
        ("support_name", "Support / portal name", MAX_DISPLAY_NAME),
        ("email_from", "Email from name", MAX_DISPLAY_NAME),
        ("brand_color", "Highlight colour", 7),
        ("primary_color", "Button colour", 7),
    ] {
        match obj.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => {
                let t = s.trim();
                if key == "brand_color" || key == "primary_color" {
                    if !t.is_empty() && !is_hex6(t) {
                        return Err(format!("{label} must be a hex colour such as #4f46e5"));
                    }
                } else {
                    if t.chars().any(|c| c.is_control()) {
                        return Err(format!("{label} must not contain control characters"));
                    }
                    if t.chars().count() > max {
                        return Err(format!("{label} must be {max} characters or fewer"));
                    }
                }
            }
            Some(_) => return Err(format!("{label} must be text")),
        }
    }
    Ok(())
}

/// Validate an incoming legacy `email_branding` document, for the old settings write.
///
/// Refuses (with the reason) rather than silently storing something the renderer would have to
/// defend against: an over-long name, a name carrying control characters, or a colour that is not a
/// hex colour. An ABSENT key is fine — that is "leave this field alone".
pub fn validate_value(v: &Value) -> Result<(), String> {
    let obj = v
        .as_object()
        .ok_or_else(|| "Branding must be an object with brand_name / brand_color".to_string())?;
    for (key, label) in [
        ("brand_name", "Brand display name"),
        ("brand_color", "Brand colour"),
        ("logo_url", "Logo URL"),
    ] {
        if let Some(raw) = obj.get(key) {
            if !raw.is_null() && !raw.is_string() {
                return Err(format!("{label} must be text"));
            }
        }
    }
    if let Some(name) = obj.get("brand_name").and_then(Value::as_str) {
        let n = name.trim();
        if n.chars().count() > MAX_BRAND_NAME {
            return Err(format!(
                "Brand display name must be {MAX_BRAND_NAME} characters or fewer"
            ));
        }
        if n.chars().any(|c| c.is_control()) {
            return Err("Brand display name must not contain control characters".into());
        }
    }
    if let Some(color) = obj.get("brand_color").and_then(Value::as_str) {
        let c = color.trim();
        if !c.is_empty() && !is_hex_color(c) {
            return Err("Brand colour must be a hex colour such as #4f46e5".into());
        }
    }
    Ok(())
}

/// `#rrggbb` exactly — the only shape the canonical `accent_color` column can hold.
pub fn is_hex6(s: &str) -> bool {
    let body = match s.strip_prefix('#') {
        Some(b) => b,
        None => return false,
    };
    body.len() == 6 && body.chars().all(|c| c.is_ascii_hexdigit())
}

/// `#rgb` / `#rrggbb` / `#rrggbbaa`.
pub fn is_hex_color(s: &str) -> bool {
    let body = match s.strip_prefix('#') {
        Some(b) => b,
        None => return false,
    };
    matches!(body.len(), 3 | 6 | 8) && body.chars().all(|c| c.is_ascii_hexdigit())
}

/// Escape text for interpolation into an HTML attribute or text node.
///
/// Small and local on purpose: this module is the only place a tenant-controlled string is written
/// into markup, and the app carries no HTML sanitiser.
pub fn escape_html(s: &str) -> String {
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

/// The legacy document shape, kept so the unit tests and any in-flight caller cannot drift.
pub fn document(brand_name: &str, brand_color: &str, logo_url: &str) -> Value {
    json!({
        "brand_name": brand_name,
        "brand_color": brand_color,
        "logo_url": logo_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(name: &str, color: &str, logo: &str) -> Branding {
        Branding {
            brand_name: name.to_string(),
            brand_color: color.to_string(),
            logo_url: logo.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_configured_is_none_so_the_change_is_additive() {
        assert_eq!(Branding::from_value(&json!({})), None);
        assert_eq!(Branding::from_value(&json!({"brand_name": "  "})), None);
        // a colour alone renders nothing, so it is not "configured"
        assert_eq!(Branding::from_value(&json!({"brand_color": "#fff"})), None);
        assert!(Branding::from_value(&json!({"logo_url": "/x.png"})).is_some());
        assert!(Branding::from_value(&json!({"brand_name": "Acme"})).is_some());
    }

    #[test]
    fn the_stored_document_round_trips() {
        let v = document("Giraudy Capital", "#0ea5e9", "/api/branding/logo/abc?v=7");
        let got = Branding::from_value(&v).expect("configured");
        assert_eq!(got.brand_name, "Giraudy Capital");
        assert_eq!(got.effective_color(), "#0ea5e9");
        assert_eq!(
            got.resolve_logo_url("https://app.coreswiftcrm.com")
                .as_deref(),
            Some("https://app.coreswiftcrm.com/api/branding/logo/abc?v=7")
        );
        assert!(!got.is_blank());
    }

    #[test]
    fn a_stored_absolute_url_is_not_prefixed_again() {
        let got = b("", "", "https://cdn.example.com/logo.png");
        assert_eq!(
            got.resolve_logo_url("https://app.coreswiftcrm.com")
                .as_deref(),
            Some("https://cdn.example.com/logo.png")
        );
        // ...and no logo at all is None, not an empty <img src="">
        assert_eq!(
            b("Acme", "", "").resolve_logo_url("https://x").as_deref(),
            None
        );
    }

    #[test]
    fn the_header_block_carries_the_logo_and_the_colour() {
        let got = b("Acme & Sons", "#0ea5e9", "/api/branding/logo/abc?v=7");
        let html = got.header_html(
            got.resolve_logo_url("https://app.coreswiftcrm.com")
                .as_deref(),
        );
        assert!(html.contains("https://app.coreswiftcrm.com/api/branding/logo/abc?v=7"));
        assert!(html.contains("border-top:3px solid #0ea5e9"));
        // the name is escaped everywhere it appears
        assert!(html.contains("Acme &amp; Sons"));
        assert!(!html.contains("Acme & Sons"));
    }

    #[test]
    fn a_name_only_branding_renders_the_name_not_a_broken_image() {
        let got = b("Acme", "#ffffff", "");
        let html = got.header_html(
            got.resolve_logo_url("https://app.coreswiftcrm.com")
                .as_deref(),
        );
        assert!(!html.contains("<img"));
        assert!(html.contains(">Acme<"));
    }

    #[test]
    fn the_support_name_is_what_a_client_facing_page_prints() {
        let got = Branding {
            brand_name: "Acme Holdings".into(),
            support_name: "Acme Support".into(),
            ..Default::default()
        };
        assert_eq!(got.display_name(), "Acme Support");
        assert!(got.text_header().starts_with("Acme Support"));
        // ...and with no support name the business name is used
        assert_eq!(b("Acme", "", "").display_name(), "Acme");
    }

    #[test]
    fn an_invalid_stored_colour_falls_back_instead_of_being_painted() {
        // A row written straight into the database bypasses the write-time check, so the renderer
        // decides again: `red;background:url(javascript:…)` must never reach a style attribute.
        let got = b("Acme", "red;background:url(javascript:alert(1))", "");
        let html = got.header_html(None);
        assert!(!html.contains("javascript"));
        assert!(html.contains(DEFAULT_BRAND_COLOR));
    }

    #[test]
    fn an_empty_brand_name_renders_no_header_at_all() {
        assert_eq!(b("", "", "").header_html(None), "");
        assert_eq!(b("", "", "").text_header(), "");
        assert_eq!(b("Acme", "", "").text_header(), "Acme\n\n");
    }

    #[test]
    fn validation_refuses_what_the_renderer_would_have_to_defend_against() {
        assert!(validate_value(&json!({"brand_name": "Acme", "brand_color": "#4f46e5"})).is_ok());
        assert!(validate_value(&json!({})).is_ok());
        assert!(validate_value(&json!({"brand_name": "A".repeat(61)})).is_err());
        assert!(validate_value(&json!({"brand_name": "A\u{0}B"})).is_err());
        assert!(validate_value(&json!({"brand_color": "red"})).is_err());
        assert!(validate_value(&json!({"brand_color": "#ggg"})).is_err());
        assert!(validate_value(&json!({"brand_color": ""})).is_ok());
        assert!(validate_value(&json!({"brand_name": 12})).is_err());
        assert!(validate_value(&json!("nope")).is_err());
    }

    #[test]
    fn the_branding_write_validates_every_field_the_screen_posts() {
        assert!(validate_write(&json!({
            "brand_name": "Acme", "support_name": "Acme Support",
            "email_from": "Acme", "brand_color": "#4f46e5"
        }))
        .is_ok());
        assert!(validate_write(&json!({})).is_ok());
        // the exact payload the portal once wrote into a <style> block
        assert!(validate_write(&json!({"brand_color": "red;background:url(x)"})).is_err());
        assert!(validate_write(&json!({"brand_color": "#4f46e5ff"})).is_err());
        assert!(validate_write(&json!({"support_name": "A".repeat(81)})).is_err());
        assert!(validate_write(&json!({"email_from": "A\u{7}B"})).is_err());
        assert!(validate_write(&json!({"brand_name": 5})).is_err());
    }

    #[test]
    fn a_brand_name_longer_than_the_cap_is_truncated_not_dropped() {
        let long = "A".repeat(200);
        let got = Branding::from_value(&json!({"brand_name": long})).unwrap();
        assert_eq!(got.brand_name.chars().count(), MAX_BRAND_NAME);
    }

    #[test]
    fn a_stored_logo_pointer_is_handed_to_a_booking_page_as_an_absolute_address() {
        // measured live 2026-12-05: booking.swiftsoftware.net opens only its own public API paths,
        // so a root-relative <img src> 404ed and the owner's uploaded logo never rendered there.
        let abs = absolute_logo("/api/branding/logo/abc?v=7");
        assert!(abs.starts_with("https://"), "got {abs}");
        assert!(abs.ends_with("/api/branding/logo/abc?v=7"), "got {abs}");
        assert_eq!(
            absolute_logo("https://cdn.example.com/x.png"),
            "https://cdn.example.com/x.png"
        );
        assert_eq!(absolute_logo("   "), "");
    }
}
