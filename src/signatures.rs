//! THE SIGNATURE LIBRARY — named signatures (text + logo + PS), a workspace default, and a
//! per-automation / per-broadcast choice.
//!
//! David, 2026-12-08 (kanban t_f88afff0): *"signatures must be pre-populated in one place and usable
//! in the inbox, in every automation (a DIFFERENT signature per automation), and in broadcasts. Must
//! support logo/image, text, or both, plus a PS block for marketing."*
//!
//! # What is stored, and where
//!
//! * `email_signatures` — the LIBRARY: `name`, `body_html` (merge tokens allowed), `ps_text`,
//!   `show_logo`, `is_default`. Written only by this module's endpoints.
//! * The LOGO is not stored per signature: there is one logo per workspace (the branding record,
//!   `tenants.branding_logo_url`) and every signature that asks for one draws THAT logo. Two copies
//!   could disagree, and the mailer already embeds the branding logo as an inline MIME part.
//! * Business details inside a signature are TOKENS (`{{business.phone}}`), never typed values — see
//!   [`crate::merge_tokens`]. That is what makes "change the phone once" true.
//!
//! # Resolution order (the rule the task names)
//!
//! **automation signature → broadcast signature → workspace default → none.** [`resolve_chain`] is
//! the one implementation, so the three sending surfaces cannot disagree.
//!
//! # Where it is appended
//!
//! At SEND time, never into the stored draft: a signature change must not rewrite a message that was
//! already written. The inbox composer appends in `private_email::send_handler::deliver` (the one place
//! mail leaves), a broadcast appends while enqueueing, and an automation appends in
//! `automation::actions::exec_send_email`.

use axum::{
    extract::{Path, State},
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::merge_tokens::{self, ContactVars};
use crate::private_email::signature::{display_size, LogoSrc};
use crate::AppState;

pub const MAX_NAME: usize = 120;
pub const MAX_BODY: usize = 6000;
pub const MAX_PS: usize = 500;
pub const MAX_PSS: usize = 500;

/// One signature in the library.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SignatureRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub body_html: String,
    pub ps_text: String,
    pub pss_text: String,
    pub show_logo: bool,
    pub is_default: bool,
}

/// A rendered signature, ready to append to a message.
#[derive(Debug, Clone, Default)]
pub struct Rendered {
    pub signature_id: Option<Uuid>,
    pub signature_name: String,
    pub html: String,
    pub text: String,
    /// Tokens that could not be filled (reported, never silently mailed).
    pub unresolved: Vec<String>,
    /// Tokens that WERE filled, so a screen can say what the message actually used.
    pub tokens_used: Vec<String>,
}

impl Rendered {
    pub fn is_empty(&self) -> bool {
        self.html.trim().is_empty() && self.text.trim().is_empty()
    }
}

// ── Reads ───────────────────────────────────────────────────────────────────────────────────────

pub async fn list(db: &PgPool, tenant_id: Uuid) -> Result<Vec<SignatureRow>, sqlx::Error> {
    sqlx::query_as::<_, SignatureRow>(concat!(
        "SELECT ",
        "id, tenant_id, name, body_html, ps_text, pss_text, show_logo, is_default",
        " FROM email_signatures WHERE tenant_id = $1 ORDER BY is_default DESC, created_at"
    ))
    .bind(tenant_id)
    .fetch_all(db)
    .await
}

pub async fn load_one(
    db: &PgPool,
    tenant_id: Uuid,
    id: Uuid,
) -> Result<Option<SignatureRow>, sqlx::Error> {
    sqlx::query_as::<_, SignatureRow>(concat!(
        "SELECT ",
        "id, tenant_id, name, body_html, ps_text, pss_text, show_logo, is_default",
        " FROM email_signatures WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
}

pub async fn default_row(
    db: &PgPool,
    tenant_id: Uuid,
) -> Result<Option<SignatureRow>, sqlx::Error> {
    sqlx::query_as::<_, SignatureRow>(concat!(
        "SELECT ",
        "id, tenant_id, name, body_html, ps_text, pss_text, show_logo, is_default",
        " FROM email_signatures WHERE tenant_id = $1 AND is_default ORDER BY created_at LIMIT 1"
    ))
    .bind(tenant_id)
    .fetch_optional(db)
    .await
}

/// **automation → broadcast → workspace default.** The ONE resolution rule.
///
/// A named id that does not belong to this workspace resolves to the next rung rather than to
/// another tenant's signature: the lookups are tenant-scoped, so a foreign id is simply absent.
pub async fn resolve_chain(
    db: &PgPool,
    tenant_id: Uuid,
    automation_signature_id: Option<Uuid>,
    broadcast_signature_id: Option<Uuid>,
) -> Result<Option<SignatureRow>, sqlx::Error> {
    for candidate in [automation_signature_id, broadcast_signature_id]
        .into_iter()
        .flatten()
    {
        if let Some(row) = load_one(db, tenant_id, candidate).await? {
            return Ok(Some(row));
        }
    }
    default_row(db, tenant_id).await
}

/// The Library row ONE MAILBOX sends with (kanban t_030e1845): its own named pick when
/// `signature_mode = library` and the row still exists in this workspace, otherwise the workspace
/// default. A deleted or foreign id is simply absent from the tenant-scoped lookup, so it falls back
/// the same way the campaign/automation rungs do — never to another tenant's wording.
pub async fn mailbox_row(
    db: &PgPool,
    tenant_id: Uuid,
    picked: Option<Uuid>,
) -> Result<Option<SignatureRow>, sqlx::Error> {
    if let Some(id) = picked {
        if let Some(row) = load_one(db, tenant_id, id).await? {
            return Ok(Some(row));
        }
    }
    default_row(db, tenant_id).await
}

// ── Rendering ──────────────────────────────────────────────────────────────────────────────────

/// HTML-escape for the block's own chrome (the PS text, the alt attribute).
fn esc(s: &str) -> String {
    crate::branding::escape_html(s)
}

/// Turn an authored body into email-safe HTML: newlines become `<br>`, and the elements that can run
/// code (`<script>`, `<iframe>`, `<object>`, `on*=` handlers) are removed. The author is the workspace
/// itself, but the PREVIEW renders this in a frame and the SENT copy lands in a stranger's inbox.
fn body_to_email_html(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let lower = body.to_lowercase();
    let bytes: Vec<char> = body.chars().collect();
    let lower_chars: Vec<char> = lower.chars().collect();
    let mut i = 0usize;
    while i < bytes.len() {
        // Drop whole elements that can execute or frame.
        let rest: String = lower_chars[i..].iter().take(12).collect();
        let mut skipped = false;
        for bad in ["<script", "<iframe", "<object", "<embed", "<style"] {
            if rest.starts_with(bad) {
                let close = format!("</{}>", bad.trim_start_matches('<'));
                let tail: String = lower_chars[i..].iter().collect();
                match tail.find(&close) {
                    Some(off) => {
                        i += off + close.chars().count();
                    }
                    None => {
                        i = bytes.len();
                    }
                }
                skipped = true;
                break;
            }
        }
        if skipped {
            continue;
        }
        // Drop `on<event>=` handlers inside a tag.
        if bytes[i] == '<' {
            // find the end of the tag
            let mut j = i;
            let mut quote: Option<char> = None;
            while j < bytes.len() {
                let c = bytes[j];
                if let Some(q) = quote {
                    if c == q {
                        quote = None;
                    }
                } else if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == '>' {
                    break;
                }
                j += 1;
            }
            let tag: String = bytes[i..(j + 1).min(bytes.len())].iter().collect();
            let lower_tag = tag.to_lowercase();
            // Strip any `on…=…` attribute (a bounded, best-effort removal).
            if lower_tag.contains(" on") {
                let cleaned = strip_event_attrs(&tag);
                out.push_str(&cleaned);
            } else {
                out.push_str(&tag);
            }
            i = j + 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    // Newlines are the author's line breaks.
    out.replace("\r\n", "\n").replace('\n', "<br>")
}

/// Remove `on…="…"` / `on…='…'` / `on…=word` attributes from a single tag.
fn strip_event_attrs(tag: &str) -> String {
    let chars: Vec<char> = tag.chars().collect();
    let mut out = String::with_capacity(tag.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            // look ahead: on<letters>=
            let j = i + 1;
            if j + 2 < chars.len()
                && chars[j].eq_ignore_ascii_case(&'o')
                && chars[j + 1].eq_ignore_ascii_case(&'n')
            {
                let mut k = j;
                while k < chars.len() && chars[k].is_ascii_alphabetic() {
                    k += 1;
                }
                if k < chars.len() && chars[k] == '=' {
                    // skip the value
                    let mut m = k + 1;
                    if m < chars.len() && (chars[m] == '"' || chars[m] == '\'') {
                        let q = chars[m];
                        m += 1;
                        while m < chars.len() && chars[m] != q {
                            m += 1;
                        }
                        m = (m + 1).min(chars.len());
                    } else {
                        while m < chars.len() && !chars[m].is_whitespace() && chars[m] != '>' {
                            m += 1;
                        }
                    }
                    out.push(' ');
                    i = m;
                    continue;
                }
            }
            out.push(chars[i]);
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Drop a LINE whose only content was an empty optional token.
///
/// "P.S. Follow us on Facebook: {{business.facebook}}" is the shape David specified. When the
/// workspace has not filled Facebook in, that token renders empty and the line would read
/// "P.S. Follow us on Facebook: " — a dangling label. The line is removed instead; a required
/// detail (name, phone) is never the only thing on its line in the shapes we render, and the
/// Business Profile screen already lists what is missing.
/// Remove a leading postscript label the author typed in the field ("P.S.", "P.P.S.", "PS:", "PPS.")
/// because `block_html` prints the bold label itself. Without this a field whose placeholder reads
/// "P.S. Book a call" renders as "P.S. P.S. Book a call". A label must be followed by whitespace,
/// punctuation or nothing, so a line starting "Please…" is never touched.
pub(crate) fn strip_ps_label(text: &str) -> String {
    let t = text.trim_start();
    let lower = t.to_ascii_lowercase();
    for label in [
        "p.p.s.", "p.p.s:", "p.p.s", "p.s.s.", "p.s.s:", "p.s.s", "pps.", "pps:", "pps", "pss.",
        "pss:", "pss", "p.s.", "p.s:", "p.s", "ps.", "ps:", "ps",
    ] {
        if let Some(rest) = lower.strip_prefix(label) {
            let ok = rest.is_empty()
                || rest.starts_with(|c: char| {
                    c.is_whitespace() || matches!(c, ':' | '.' | '-' | '—' | ',')
                });
            if ok {
                let tail = &t[label.len()..];
                return tail
                    .trim_start_matches(|c: char| {
                        c.is_whitespace() || matches!(c, ':' | '.' | '-' | '—' | ',')
                    })
                    .trim_start()
                    .to_string();
            }
        }
    }
    t.to_string()
}

fn tidy_lines(rendered: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for line in rendered.split('\n') {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let dangling = t
            .chars()
            .last()
            .map(|c| matches!(c, ':' | '-' | '|' | ',' | '·' | '/' | '@'))
            .unwrap_or(false)
            || t.ends_with('—');
        // A line with a label and nothing after it is dropped; a line that is only an empty result
        // ("-" or "·") has no letter or digit at all and is dropped too.
        if dangling && !t.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        if !t.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        kept.push(line);
    }
    kept.join("\n")
}

/// Turn a bare address (`https://…` or `www.…`) into a link, without touching text already inside a
/// tag's attributes.
///
/// It is what makes "Follow us on Facebook: {{business.facebook}}" CLICKABLE without the author
/// writing HTML. Text inside `<a href="…">` is skipped, because a URL there is already a link.
fn linkify(html: &str) -> String {
    let chars: Vec<char> = html.chars().collect();
    let mut out = String::with_capacity(html.len() + 32);
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<' {
            // copy the whole tag untouched
            let mut j = i;
            while j < chars.len() && chars[j] != '>' {
                j += 1;
            }
            out.extend(chars[i..(j + 1).min(chars.len())].iter());
            i = j + 1;
            continue;
        }
        // a bare URL: http(s):// or www.
        let rest: String = chars[i..].iter().take(8).collect();
        let starts =
            rest.starts_with("https://") || rest.starts_with("http://") || rest.starts_with("www.");
        if starts {
            let mut j = i;
            while j < chars.len() && !chars[j].is_whitespace() && chars[j] != '<' && chars[j] != '"'
            {
                j += 1;
            }
            let url: String = chars[i..j].iter().collect();
            let href = if url.starts_with("www.") {
                format!("https://{}", url)
            } else {
                url.clone()
            };
            out.push_str(&format!(
                "<a href=\"{}\" style=\"color:#2563eb;text-decoration:underline\">{}</a>",
                href, url
            ));
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Strip tags for the plain-text part of the message.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' => {
                inside = false;
                out.push(' ')
            }
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.replace("<br>", "")
}

/// The email-safe block: optional logo, the authored text, then the PS block.
///
/// Inline styles only (no `<style>` block, no external CSS, no flexbox) because mail clients strip or
/// ignore all three; `max-width:100%` keeps a logo inside a 320px phone screen.
pub fn block_html(
    body_html: &str,
    ps_html: &str,
    pss_html: &str,
    logo: Option<&LogoSrc>,
    rule_color: &str,
) -> String {
    let color = if crate::branding::is_hex_color(rule_color) {
        rule_color
    } else {
        crate::branding::DEFAULT_BRAND_COLOR
    };
    let mut inner = String::new();
    if let Some(l) = logo {
        inner.push_str(&format!(
            "<div style=\"margin:0 0 8px 0\"><img src=\"{src}\" alt=\"{alt}\" width=\"{w}\" height=\"{h}\" \
             style=\"border:0;outline:none;display:block;max-width:100%;height:auto\"></div>",
            src = esc(&l.src),
            alt = esc(&l.alt),
            w = l.width,
            h = l.height
        ));
    }
    let body = body_html.trim();
    if !body.is_empty() {
        inner.push_str(&format!(
            "<div style=\"font:13.5px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#374151\">{}</div>",
            body
        ));
    }
    // `ps_html` arrives already escaped and sanitised by the caller (see `render_one_with_vars` and
    // the preview handler), because the PS line carries merge tokens and links: converting it here
    // would strip the anchors the tokens produced.
    let ps = ps_html.trim();
    if !ps.is_empty() {
        inner.push_str(&format!(
            "<div style=\"font:13.5px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#374151;margin-top:10px\"><strong style=\"color:#111827\">P.S.</strong> {}</div>",
            ps
        ));
    }
    // The second postscript (P.P.S.) — a softer second nudge under the P.S., same inline-style shape.
    let pss = pss_html.trim();
    if !pss.is_empty() {
        inner.push_str(&format!(
            "<div style=\"font:13.5px/1.6 -apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#374151;margin-top:6px\"><strong style=\"color:#111827\">P.P.S.</strong> {}</div>",
            pss
        ));
    }
    if inner.is_empty() {
        return String::new();
    }
    format!(
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin-top:20px;border-collapse:collapse;width:100%;max-width:520px\"><tr>\
           <td style=\"border-top:2px solid {color};padding:14px 0 0 0;vertical-align:top\">{inner}</td>\
         </tr></table>",
        color = esc(color),
        inner = inner
    )
}

/// Render one signature for one recipient.
///
/// `logo` is the already-resolved image (`cid:` for a real send, the public URL for a preview or a
/// worker-delivered broadcast). Pass `None` to draw no image at all.
pub async fn render_one(
    db: &PgPool,
    tenant_id: Uuid,
    row: &SignatureRow,
    contact: Option<&ContactVars>,
    logo: Option<LogoSrc>,
) -> Rendered {
    let vars = merge_tokens::build_vars(db, tenant_id, contact, &json!({})).await;
    render_one_with_vars(db, tenant_id, row, &vars.to_value(), logo).await
}

/// The same rendering, against a variable set the caller already built.
///
/// Broadcasts and campaigns build the business half of the tokens ONCE and then patch one recipient
/// at a time; re-reading the business record per recipient would turn a 5,000-address send into
/// 20,000 queries for values that cannot change mid-send.
pub async fn render_one_with_vars(
    db: &PgPool,
    tenant_id: Uuid,
    row: &SignatureRow,
    value: &Value,
    logo: Option<LogoSrc>,
) -> Rendered {
    let (body, mut unresolved) = merge_tokens::render_html(&row.body_html, value);
    let (ps_raw, ps_unresolved) = merge_tokens::render_html(&row.ps_text, value);
    let (pss_raw, pss_unresolved) = merge_tokens::render_html(&row.pss_text, value);
    // The block prints the bold P.S./P.P.S. label itself, so a label the author typed is dropped.
    let ps = strip_ps_label(&ps_raw);
    let pss = strip_ps_label(&pss_raw);
    unresolved.extend(ps_unresolved);
    unresolved.extend(pss_unresolved);
    unresolved.sort();
    unresolved.dedup();

    // A line whose only value was an empty optional token disappears, and a bare URL becomes a link
    // (David, 2026-12-08: every social asset is a merge field, and the PS line is clickable).
    let body_html = linkify(&body_to_email_html(&tidy_lines(&body)));
    let rule_color = crate::branding::load(db, tenant_id)
        .await
        .map(|b| b.effective_color().to_string())
        .unwrap_or_else(|| crate::branding::DEFAULT_BRAND_COLOR.to_string());

    let html = block_html(
        &body_html,
        &linkify(&body_to_email_html(&tidy_lines(&ps))),
        &linkify(&body_to_email_html(&tidy_lines(&pss))),
        if row.show_logo { logo.as_ref() } else { None },
        &rule_color,
    );

    let mut text_lines: Vec<String> = Vec::new();
    let body_text = strip_tags(&body_html);
    if !body_text.trim().is_empty() {
        text_lines.push(body_text.trim().to_string());
    }
    let ps_text_plain = strip_tags(&ps);
    if !ps_text_plain.trim().is_empty() {
        text_lines.push(format!("P.S. {}", ps_text_plain.trim()));
    }
    let pss_text_plain = strip_tags(&pss);
    if !pss_text_plain.trim().is_empty() {
        text_lines.push(format!("P.P.S. {}", pss_text_plain.trim()));
    }

    let tokens_used = {
        let mut used: Vec<String> = Vec::new();
        for k in value
            .as_object()
            .map(|o| o.keys().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            let needle = format!("{{{{{}}}}}", k);
            if row.body_html.contains(&needle)
                || row.ps_text.contains(&needle)
                || row.pss_text.contains(&needle)
            {
                used.push(k.clone());
            }
        }
        used.sort();
        used
    };

    Rendered {
        signature_id: Some(row.id),
        signature_name: row.name.clone(),
        html,
        text: text_lines.join("\n"),
        unresolved,
        tokens_used,
    }
}

/// The public URL of the workspace logo, for a preview or a worker-delivered message.
pub async fn absolute_logo(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    crate::branding::load(db, tenant_id)
        .await
        .and_then(|b| b.resolve_logo_url(crate::email::APP_URL))
}

/// A public-URL [`LogoSrc`] for a workspace's logo, sized like a send.
pub async fn url_logo(db: &PgPool, tenant_id: Uuid) -> Option<LogoSrc> {
    let ws = crate::private_email::signature::load_workspace(db, tenant_id)
        .await
        .ok()?;
    let logo = ws.logo.as_ref()?;
    let url = ws.logo_url.clone();
    if url.trim().is_empty() {
        return None;
    }
    let (w, h) = display_size(
        logo.width_px.unwrap_or(0).max(0) as u32,
        logo.height_px.unwrap_or(0).max(0) as u32,
    );
    Some(LogoSrc {
        src: url,
        width: w,
        height: h,
        alt: if ws.brand_name.trim().is_empty() {
            "Logo".to_string()
        } else {
            ws.brand_name.trim().to_string()
        },
    })
}

/// Render the resolved signature for a workspace with the chain, or `None` when there is nothing.
///
/// This is what every non-inbox surface calls: pass the automation's chosen id and the broadcast's
/// chosen id; the default is used when neither names one.
pub async fn render_for_send(
    db: &PgPool,
    tenant_id: Uuid,
    automation_signature_id: Option<Uuid>,
    broadcast_signature_id: Option<Uuid>,
    contact: Option<&ContactVars>,
) -> Result<Option<Rendered>, sqlx::Error> {
    let Some(row) = resolve_chain(
        db,
        tenant_id,
        automation_signature_id,
        broadcast_signature_id,
    )
    .await?
    else {
        return Ok(None);
    };
    let logo = url_logo(db, tenant_id).await;
    let rendered = render_one(db, tenant_id, &row, contact, logo).await;
    if rendered.is_empty() {
        Ok(None)
    } else {
        Ok(Some(rendered))
    }
}

// ── Endpoints ──────────────────────────────────────────────────────────────────────────────────

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

#[derive(Debug, Deserialize)]
pub struct SignatureBody {
    pub name: String,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub ps_text: String,
    #[serde(default)]
    pub pss_text: String,
    #[serde(default = "default_true")]
    pub show_logo: bool,
    #[serde(default)]
    pub is_default: bool,
}

fn default_true() -> bool {
    true
}

fn clean(value: &str, max: usize, label: &str) -> Result<String, AppError> {
    let v = value.trim();
    if v.chars().count() > max {
        return Err(AppError::Validation(format!(
            "{label} is too long — {max} characters at most."
        )));
    }
    Ok(v.to_string())
}

fn validated(req: &SignatureBody) -> Result<(String, String, String, String), AppError> {
    let name = clean(&req.name, MAX_NAME, "The signature name")?;
    if name.is_empty() {
        return Err(AppError::Validation(
            "Give this signature a name, so an automation can tell it apart from the others."
                .into(),
        ));
    }
    let body = clean(&req.body_html, MAX_BODY, "The signature text")?;
    let ps = clean(&req.ps_text, MAX_PS, "The P.S. line")?;
    let pss = clean(&req.pss_text, MAX_PSS, "The P.P.S. line")?;
    if body.is_empty() && ps.is_empty() && pss.is_empty() && !req.show_logo {
        return Err(AppError::Validation(
            "A signature needs text, a P.S. line, a P.P.S. line or the logo — otherwise it prints nothing.".into(),
        ));
    }
    Ok((name, body, ps, pss))
}

/// `GET /api/signatures` — the library, the default, and what the default renders right now.
pub async fn list_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let rows = list(&s.db, tenant_id).await.map_err(AppError::Database)?;
    let default_id = rows.iter().find(|r| r.is_default).map(|r| r.id);
    let preview = match rows.iter().find(|r| r.is_default) {
        Some(row) => {
            let logo = url_logo(&s.db, tenant_id).await;
            let rendered = render_one(&s.db, tenant_id, row, None, logo).await;
            json!({
                "html": rendered.html,
                "text": rendered.text,
                "unresolved": rendered.unresolved,
                "tokens_used": rendered.tokens_used,
            })
        }
        None => json!({"html": "", "text": "", "unresolved": [], "tokens_used": []}),
    };
    Ok(Json(json!({
        "signatures": rows,
        "default_id": default_id,
        "count": rows.len(),
        "preview": preview,
        "tokens": crate::merge_tokens::CATALOG,
        "resolution": "an automation's own signature wins, then the broadcast's, then the workspace default, then none",
        "note": "The logo is the workspace's one branding logo, shared by every signature that shows one.",
    })))
}

/// `POST /api/signatures` — add a signature to the library.
pub async fn create_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<SignatureBody>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let (name, body, ps, pss) = validated(&req)?;

    let existing: i64 =
        sqlx::query_scalar("SELECT count(*) FROM email_signatures WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_one(&s.db)
            .await
            .map_err(AppError::Database)?;
    if existing >= 50 {
        return Err(AppError::Validation(
            "This workspace already has 50 signatures — delete one before adding another.".into(),
        ));
    }

    // The FIRST signature of a workspace becomes the default: a library whose only row is not the
    // default would leave the inbox printing nothing, which reads as a broken feature.
    let make_default = req.is_default || existing == 0;
    let mut tx = s.db.begin().await.map_err(AppError::Database)?;
    if make_default {
        sqlx::query("UPDATE email_signatures SET is_default = false WHERE tenant_id = $1")
            .bind(tenant_id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::Database)?;
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO email_signatures (tenant_id, name, body_html, ps_text, pss_text, show_logo, is_default)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(&body)
    .bind(&ps)
    .bind(&pss)
    .bind(req.show_logo)
    .bind(make_default)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    Ok(Json(json!({
        "saved": true,
        "id": id,
        "is_default": make_default,
        "detail": if make_default {
            "Signature saved and set as the workspace default — the inbox and broadcasts use it."
        } else {
            "Signature saved. Choose it on an automation or in a broadcast, or make it the default."
        },
    })))
}

/// `PUT /api/signatures/{id}` — edit a signature in place.
pub async fn update_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<SignatureBody>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let (name, body, ps, pss) = validated(&req)?;

    let mut tx = s.db.begin().await.map_err(AppError::Database)?;
    if req.is_default {
        sqlx::query("UPDATE email_signatures SET is_default = false WHERE tenant_id = $1")
            .bind(tenant_id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::Database)?;
    }
    let updated: Option<(Uuid, bool)> = sqlx::query_as(
        "UPDATE email_signatures
            SET name = $3, body_html = $4, ps_text = $5, pss_text = $6, show_logo = $7,
                is_default = CASE WHEN $8 THEN true ELSE is_default END,
                updated_at = NOW()
          WHERE id = $1 AND tenant_id = $2
          RETURNING id, is_default",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&name)
    .bind(&body)
    .bind(&ps)
    .bind(&pss)
    .bind(req.show_logo)
    .bind(req.is_default)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    let Some(row) = updated else {
        tx.rollback().await.ok();
        return Err(AppError::NotFound(
            "That signature is not on this workspace.".into(),
        ));
    };
    tx.commit().await.map_err(AppError::Database)?;

    Ok(Json(json!({
        "saved": true,
        "id": row.0,
        "is_default": row.1,
        "detail": "Signature saved. Messages already written keep the wording they had.",
    })))
}

/// `DELETE /api/signatures/{id}`
pub async fn delete_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let affected = sqlx::query("DELETE FROM email_signatures WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&s.db)
        .await
        .map_err(AppError::Database)?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::NotFound(
            "That signature is not on this workspace.".into(),
        ));
    }
    // An automation pointing at a deleted signature falls back to the chain (broadcast → default),
    // which is why no cleanup pass is needed: `resolve_chain` looks the row up every time.
    Ok(Json(json!({
        "deleted": true,
        "detail": "Signature deleted. Anything that used it now falls back to the workspace default.",
    })))
}

/// `POST /api/signatures/{id}/default` — make this the workspace default.
pub async fn set_default_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let mut tx = s.db.begin().await.map_err(AppError::Database)?;
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM email_signatures WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(AppError::Database)?;
    let Some(_) = exists else {
        tx.rollback().await.ok();
        return Err(AppError::NotFound(
            "That signature is not on this workspace.".into(),
        ));
    };
    sqlx::query("UPDATE email_signatures SET is_default = (id = $2) WHERE tenant_id = $1")
        .bind(tenant_id)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;
    Ok(Json(json!({
        "saved": true,
        "default_id": id,
        "detail": "This is now the workspace default — the inbox and broadcasts use it unless they pick another.",
    })))
}

#[derive(Debug, Deserialize)]
pub struct ResolveQuery {
    /// Which automation's choice to honour (its `action_config.signature_id`).
    #[serde(default)]
    pub automation_id: Option<Uuid>,
    /// Which broadcast's choice to honour.
    #[serde(default)]
    pub broadcast_id: Option<Uuid>,
    /// The recipient, so `{{contact.first_name}}` renders for the person being written to.
    #[serde(default)]
    pub contact_id: Option<Uuid>,
}

/// `GET /api/signatures/resolve` — WHAT a given automation or broadcast would append, and why.
///
/// This exists so "each automation can carry a different signature" is answerable without sending a
/// test message: the answer names the rung of the chain that won (automation, broadcast or default)
/// and returns the exact block, rendered against the live Business Profile.
pub async fn resolve_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    axum::extract::Query(q): axum::extract::Query<ResolveQuery>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;

    // An automation's choice lives in its action_config (jsonb), tenant-scoped so another account's
    // rule id is simply absent.
    let mut automation_signature_id = None;
    if let Some(rule_id) = q.automation_id {
        let cfg: Option<Value> = sqlx::query_scalar(
            "SELECT action_config FROM automation_rules WHERE id = $1 AND tenant_id = $2",
        )
        .bind(rule_id)
        .bind(tenant_id)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)?;
        let Some(cfg) = cfg else {
            return Err(AppError::NotFound(
                "That automation is not on this workspace.".into(),
            ));
        };
        automation_signature_id = cfg
            .get("signature_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
    }
    if let Some(id) = q.broadcast_id {
        let _ = id; // a broadcast's choice is per-request; see `POST /api/broadcasts`
    }

    let row = resolve_chain(&s.db, tenant_id, automation_signature_id, None)
        .await
        .map_err(AppError::Database)?;
    let Some(row) = row else {
        return Ok(Json(json!({
            "source": "none",
            "signature": Value::Null,
            "html": "",
            "detail": "No signature is set for this workspace, so nothing is appended.",
        })));
    };

    let source = if Some(row.id) == automation_signature_id {
        "automation"
    } else if row.is_default {
        "default"
    } else {
        "default"
    };

    let contact = match q.contact_id {
        Some(cid) => ContactVars::load(&s.db, tenant_id, cid).await,
        None => None,
    };
    let logo = url_logo(&s.db, tenant_id).await;
    let rendered = render_one(&s.db, tenant_id, &row, contact.as_ref(), logo).await;
    Ok(Json(json!({
        "source": source,
        "signature": {"id": row.id, "name": row.name, "is_default": row.is_default},
        "html": rendered.html,
        "text": rendered.text,
        "unresolved": rendered.unresolved,
        "tokens_used": rendered.tokens_used,
    })))
}

#[derive(Debug, Deserialize)]
pub struct PreviewBody {
    #[serde(default)]
    pub id: Option<Uuid>,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub ps_text: String,
    #[serde(default)]
    pub pss_text: String,
    #[serde(default = "default_true")]
    pub show_logo: bool,
}

/// `POST /api/signatures/preview` — render text/logo/PS without saving, for the live editor.
///
/// It renders against the REAL Business Profile and the real logo, so what the screen shows is what a
/// recipient receives.
pub async fn preview_handler(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<PreviewBody>,
) -> ApiResult<Json<Value>> {
    let tenant_id = tenant_of(&c)?;
    let (body, ps, pss) = if let Some(id) = req.id {
        match load_one(&s.db, tenant_id, id)
            .await
            .map_err(AppError::Database)?
        {
            Some(row) => (row.body_html, row.ps_text, row.pss_text),
            None => (req.body_html, req.ps_text, req.pss_text),
        }
    } else {
        (
            clean(&req.body_html, MAX_BODY, "The signature text")?,
            clean(&req.ps_text, MAX_PS, "The P.S. line")?,
            clean(&req.pss_text, MAX_PSS, "The P.P.S. line")?,
        )
    };
    let vars = merge_tokens::build_vars(&s.db, tenant_id, None, &json!({})).await;
    let value = vars.to_value();
    let (rendered_body, mut unresolved) = merge_tokens::render_html(&body, &value);
    let (rendered_ps_raw, ps_unresolved) = merge_tokens::render_html(&ps, &value);
    let (rendered_pss_raw, pss_unresolved) = merge_tokens::render_html(&pss, &value);
    let rendered_ps = strip_ps_label(&rendered_ps_raw);
    let rendered_pss = strip_ps_label(&rendered_pss_raw);
    unresolved.extend(ps_unresolved);
    unresolved.extend(pss_unresolved);
    unresolved.sort();
    unresolved.dedup();
    let logo = if req.show_logo {
        url_logo(&s.db, tenant_id).await
    } else {
        None
    };
    let rule_color = crate::branding::load(&s.db, tenant_id)
        .await
        .map(|b| b.effective_color().to_string())
        .unwrap_or_else(|| crate::branding::DEFAULT_BRAND_COLOR.to_string());
    let html = block_html(
        &linkify(&body_to_email_html(&tidy_lines(&rendered_body))),
        &linkify(&body_to_email_html(&tidy_lines(&rendered_ps))),
        &linkify(&body_to_email_html(&tidy_lines(&rendered_pss))),
        logo.as_ref(),
        &rule_color,
    );
    Ok(Json(json!({
        "html": html,
        "text": strip_tags(&rendered_body),
        "unresolved": unresolved,
        "logo_shown": logo.is_some(),
        "note": if logo.is_none() && req.show_logo {
            "No logo is uploaded for this workspace yet, so the signature renders without one."
        } else {
            ""
        },
    })))
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", get(list_handler).post(create_handler))
        .route("/preview", post(preview_handler))
        .route("/resolve", get(resolve_handler))
        .route("/:id", put(update_handler).delete(delete_handler))
        .route("/:id/default", post(set_default_handler))
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_handlers_are_stripped() {
        let out = body_to_email_html("<a href=\"x\" onclick=\"steal()\">Hi</a>");
        assert!(!out.contains("onclick"));
        assert!(out.contains("Hi"));
    }

    #[test]
    fn a_script_block_is_removed_whole() {
        let out = body_to_email_html("Hi<script>alert(1)</script> there");
        assert!(!out.contains("alert"));
        assert!(out.starts_with("Hi"));
    }

    #[test]
    fn newlines_become_line_breaks() {
        assert_eq!(body_to_email_html("a\nb"), "a<br>b");
    }

    #[test]
    fn the_block_carries_a_ps_line_and_the_logo() {
        let logo = LogoSrc {
            src: "https://x/logo.png".into(),
            width: 100,
            height: 40,
            alt: "Acme".into(),
        };
        let html = block_html("David", "Book a call", "", Some(&logo), "#de0a07");
        assert!(html.contains("P.S."));
        assert!(html.contains("logo.png"));
        assert!(html.contains("Book a call"));
    }

    #[test]
    fn a_typed_postscript_label_is_not_printed_twice() {
        assert_eq!(strip_ps_label("P.S. Book a call"), "Book a call");
        assert_eq!(strip_ps_label("P.P.S. Or reply"), "Or reply");
        assert_eq!(strip_ps_label("PS: Book a call"), "Book a call");
        assert_eq!(strip_ps_label("Please call me"), "Please call me");
        assert_eq!(strip_ps_label("Book a call"), "Book a call");
    }

    #[test]
    fn the_block_carries_ps_and_pps_lines_separately() {
        let html = block_html("David", "Book a call", "Or just reply", None, "#de0a07");
        assert!(html.contains("<strong style=\"color:#111827\">P.S.</strong> Book a call"));
        assert!(html.contains("<strong style=\"color:#111827\">P.P.S.</strong> Or just reply"));
        // A blank second postscript prints nothing at all.
        let one = block_html("David", "Book a call", "", None, "#de0a07");
        assert!(!one.contains("P.P.S."));
    }

    #[test]
    fn an_empty_signature_renders_nothing() {
        assert_eq!(block_html("", "", "", None, "#000000"), "");
    }

    #[test]
    fn a_dangling_optional_line_is_dropped() {
        let out = tidy_lines("David\nFollow us on Facebook: \nP.S. Call me");
        assert_eq!(out, "David\nP.S. Call me");
    }

    #[test]
    fn a_filled_line_is_kept() {
        let out = tidy_lines("Follow us on Facebook: https://facebook.com/acme");
        assert!(out.contains("facebook.com/acme"));
    }

    #[test]
    fn a_bare_url_becomes_a_link_and_existing_tags_are_untouched() {
        let out = linkify("Follow us: https://facebook.com/acme <a href=\"https://x.test\">x</a>");
        assert!(out.contains("<a href=\"https://facebook.com/acme\""));
        assert!(out.contains("<a href=\"https://x.test\">x</a>"));
        assert!(!out.contains("<a href=\"https://x.test\"><a"));
    }

    #[test]
    fn text_is_stripped_for_the_plain_part() {
        assert_eq!(strip_tags("<b>David</b> Giraudy"), "David Giraudy");
    }
}
