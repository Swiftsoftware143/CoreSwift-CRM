//! Server-side HTML sanitiser for a received message's body (kanban item 1, 2027-01-01).
//!
//! An inbound message's HTML part is attacker-controlled markup rendered for a human to read.
//! Before this the detail route (`messages_handler::get_message`) returned it exactly as stored,
//! so an HTML email whose entire content IS a link (a "click to continue" verification mail) had
//! nothing safely clickable in it at all.
//!
//! `ammonia` (which wraps `html5ever` — the real HTML5 parsing algorithm, not a guess at one) does
//! the security-critical work: it strips `<script>`/`<style>`/`<iframe>`/`<object>`/`<embed>`/
//! `<form>`/`<meta>`, drops every `on*` event-handler attribute and every `style` attribute (so
//! nothing in the message can position itself over the reader's UI), and restricts every
//! URL-bearing attribute to an explicit scheme allowlist — no `javascript:`, no `data:`. A
//! hand-rolled regex/string-replace sanitiser was deliberately NOT written for this: malformed or
//! obfuscated markup routinely survives a naive find/replace pass (mismatched quotes, mutation-XSS
//! shapes), which is exactly the class of bug a real HTML5 parser does not have.
//!
//! What ammonia does not do is RENAME an attribute, which is what "block remote images until the
//! reader allows them" needs (`src` has to become `data-blocked-src` so nothing loads on its
//! own). That rename runs as a second pass over ammonia's OWN serialised output — never over the
//! sender's raw markup. That ordering is what makes a plain `<img\b[^>]*>` regex safe here: the
//! serialiser that produced this string always double-quotes attribute values and entity-escapes a
//! literal `>` or `"` that appears inside one, so a scan for the next unescaped `>` can never be
//! fooled by attacker-chosen quoting the way it could be on the original, untrusted HTML.
//!
//! `cid:` is the one scheme kept alive through both passes on purpose: it is not a scheme a
//! browser ever fetches on its own, and `attachments::rewrite_inline_images` resolves it
//! afterwards against THIS account's own stored attachment, never against anything the sender's
//! markup points at.

use std::sync::OnceLock;

use regex::{Captures, Regex};

/// The attribute name this module writes to mark a blocked image. Never in ammonia's own
/// attribute allowlist, so a sender cannot plant a fake one: this name only ever reaches the
/// output because THIS function wrote it, after sanitisation, never before it.
const BLOCKED_IMAGE_ATTR: &str = "data-blocked-src";

/// Sanitise a received message's HTML body for display. Structure, links, images and tables
/// survive; nothing that can run code, disguise its destination, or draw over the reader's UI
/// does. A remote (or `data:`) image is left un-loadable until the reader opts in — see
/// `data-blocked-src` above, which the client treats as "images blocked, tap to show".
pub fn sanitize_html(raw: &str) -> String {
    let cleaned = builder().clean(raw).to_string();
    block_remote_images(&cleaned)
}

fn builder() -> ammonia::Builder<'static> {
    let mut b = ammonia::Builder::default();
    b
        // Only a person can act on one of these; everything else ammonia allows by default
        // (tel:, sms:, geo:, bitcoin:, …) is dropped, and so — decisively — are `javascript:` and
        // `data:`, which were never in ammonia's default allowlist to begin with. `cid` stays only
        // so the inline-attachment rewrite downstream still has something to resolve; seeing it
        // here a second time (after `clean_content_tags`/the attribute allowlist) is what keeps a
        // branded logo or an inline screenshot rendering instead of turning into a broken image.
        .url_schemes(["http", "https", "mailto", "cid"].into_iter().collect())
        // Ammonia's own default, stated explicitly so it cannot silently drift: every surviving
        // link opens without handing the destination a reference to this page, and without
        // letting the destination control it.
        .link_rel(Some("noopener noreferrer"))
        // The other half of "a link in mail must be safe to click" — it opens in its own tab
        // rather than navigating the reader away from the inbox.
        .set_tag_attribute_value("a", "target", "_blank");
    b
}

fn img_tag_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)<img\b[^>]*>"#).unwrap())
}

fn img_src_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\bsrc="([^"]*)""#).unwrap())
}

/// Rename `<img src="…">` to `data-blocked-src="…"` everywhere the value is not a `cid:`
/// reference. Runs ONLY on ammonia's already-sanitised, well-formed output (see the module doc
/// for why that is what makes a regex pass over `<img>` tags safe).
fn block_remote_images(html: &str) -> String {
    img_tag_pattern()
        .replace_all(html, |tag: &Captures<'_>| {
            let tag = &tag[0];
            img_src_pattern()
                .replace(tag, |src: &Captures<'_>| {
                    let value = &src[1];
                    if value.trim().to_ascii_lowercase().starts_with("cid:") {
                        src[0].to_string()
                    } else {
                        format!("{BLOCKED_IMAGE_ATTR}=\"{value}\"")
                    }
                })
                .into_owned()
        })
        .into_owned()
}

fn link_token_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://[^\s<>"']+|[a-z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+"#,
        )
        .unwrap()
    })
}

/// Turn bare URLs and email addresses in a PLAIN-TEXT body into real, clickable links — the
/// server-side counterpart to `sanitize_html` for a message that has no HTML part at all. Without
/// this, a plain-text message whose only useful content is a URL (or "write to
/// support@example.com") is unclickable text — the same defect an unsanitised HTML body had, just
/// for the other body format.
///
/// The whole output is escaped: literal text through `branding::escape_html`, and the link text
/// and `href` value are the same escaped token, so nothing the sender wrote is interpreted as
/// markup.
pub fn linkify_plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    for m in link_token_pattern().find_iter(text) {
        let (token, token_end) = trim_trailing_punctuation(&text[m.start()..m.end()]);
        if token.is_empty() {
            continue;
        }
        out.push_str(&crate::branding::escape_html(&text[last..m.start()]));
        out.push_str(&anchor_for(token));
        last = m.start() + token_end;
    }
    out.push_str(&crate::branding::escape_html(&text[last..]));
    out
}

/// A sentence commonly wraps a trailing URL/address in punctuation that is not part of it
/// ("see http://example.com."). Strips it from the end only, and returns the byte length of what
/// is left so the caller can resume scanning after exactly what it used.
fn trim_trailing_punctuation(token: &str) -> (&str, usize) {
    let mut end = token.len();
    while end > 0 {
        let ch = token[..end]
            .chars()
            .next_back()
            .expect("end > 0 means at least one char remains");
        if matches!(
            ch,
            '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '\'' | '"'
        ) {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    (&token[..end], end)
}

fn anchor_for(token: &str) -> String {
    let esc = crate::branding::escape_html(token);
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        format!(r#"<a href="{esc}" target="_blank" rel="noopener noreferrer">{esc}</a>"#)
    } else {
        format!(r#"<a href="mailto:{esc}">{esc}</a>"#)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_tag_is_removed_with_its_content() {
        let out = sanitize_html("<p>hi</p><script>alert(document.cookie)</script><p>bye</p>");
        assert!(!out.to_ascii_lowercase().contains("<script"));
        assert!(!out.contains("alert"));
        assert!(out.contains("hi"));
        assert!(out.contains("bye"));
    }

    #[test]
    fn an_event_handler_attribute_is_removed() {
        let out = sanitize_html(r#"<img src="cid:logo" onerror="alert(1)" alt="logo">"#);
        assert!(!out.contains("onerror"));
        assert!(!out.contains("alert"));
    }

    #[test]
    fn iframe_object_embed_form_and_meta_refresh_are_removed() {
        let out = sanitize_html(
            r#"<iframe src="https://evil.example"></iframe>
               <object data="https://evil.example"></object>
               <embed src="https://evil.example">
               <form action="https://evil.example"><input></form>
               <meta http-equiv="refresh" content="0;url=https://evil.example">
               <p>still here</p>"#,
        );
        let lower = out.to_ascii_lowercase();
        assert!(!lower.contains("<iframe"));
        assert!(!lower.contains("<object"));
        assert!(!lower.contains("<embed"));
        assert!(!lower.contains("<form"));
        assert!(!lower.contains("<meta"));
        assert!(!lower.contains("evil.example"));
        assert!(out.contains("still here"));
    }

    #[test]
    fn a_javascript_href_is_neutralised() {
        let out = sanitize_html(r#"<a href="javascript:alert(1)">click to continue</a>"#);
        assert!(!out.to_ascii_lowercase().contains("javascript:"));
        assert!(out.contains("click to continue"));
    }

    #[test]
    fn a_data_uri_href_is_neutralised() {
        let out = sanitize_html(r#"<a href="data:text/html;base64,PHNjcmlwdD4=">open</a>"#);
        assert!(!out.contains("data:text/html"));
    }

    #[test]
    fn a_surviving_link_opens_safely() {
        let out = sanitize_html(r#"<a href="https://example.com">visit</a>"#);
        assert!(out.contains(r#"href="https://example.com""#));
        assert!(out.contains(r#"target="_blank""#));
        assert!(out.contains("noopener"));
        assert!(out.contains("noreferrer"));
    }

    #[test]
    fn only_http_https_and_mailto_hrefs_survive() {
        let out = sanitize_html(r#"<a href="tel:+15551234567">call</a>"#);
        assert!(!out.contains("tel:"));
        let out = sanitize_html(r#"<a href="mailto:a@example.com">email</a>"#);
        assert!(out.contains("mailto:a@example.com"));
    }

    #[test]
    fn a_remote_image_src_is_blocked_and_never_auto_loads() {
        let out = sanitize_html(r#"<img src="http://tracker.example/pixel.gif" alt="x">"#);
        // No live src= attribute survives: the only "src=" left is the tail of data-blocked-src=.
        assert!(!out.contains(r#" src="http"#));
        assert!(out.contains(r#"data-blocked-src="http://tracker.example/pixel.gif""#));
    }

    #[test]
    fn a_data_uri_image_is_also_blocked() {
        let out = sanitize_html(r#"<img src="data:image/png;base64,AAAA" alt="x">"#);
        // ammonia already drops a data: src outright, so the image can never load; the tag
        // survives without any src and no data: bytes remain in the output.
        assert!(!out.contains("data:"));
        assert!(!out.contains(" src="));
        assert!(out.contains("<img"));
    }

    #[test]
    fn a_cid_image_src_survives_untouched_for_the_inline_rewrite() {
        let out = sanitize_html(r#"<img src="cid:logo.png" alt="logo">"#);
        assert!(out.contains(r#"src="cid:logo.png""#));
        assert!(!out.contains("data-blocked-src"));
    }

    #[test]
    fn a_style_attribute_that_could_position_over_the_ui_is_stripped() {
        let out = sanitize_html(
            r#"<div style="position:fixed;top:0;left:0;z-index:99999;background:#fff">overlay</div>"#,
        );
        assert!(!out.contains("position"));
        assert!(!out.contains("z-index"));
        assert!(out.contains("overlay"));
    }

    #[test]
    fn structure_links_images_and_tables_are_kept() {
        let out = sanitize_html(
            r#"<table><tr><td><a href="https://example.com">link</a></td><td><img src="cid:a" alt="a"></td></tr></table>"#,
        );
        assert!(out.contains("<table"));
        assert!(out.contains("<a "));
        assert!(out.contains("<img"));
    }

    #[test]
    fn a_plain_url_is_linkified() {
        let out = linkify_plain("see https://example.com/path?x=1 for details");
        assert_eq!(
            out,
            r#"see <a href="https://example.com/path?x=1" target="_blank" rel="noopener noreferrer">https://example.com/path?x=1</a> for details"#
        );
    }

    #[test]
    fn a_trailing_sentence_period_is_not_part_of_the_link() {
        let out = linkify_plain("Visit https://example.com.");
        assert_eq!(
            out,
            r#"Visit <a href="https://example.com" target="_blank" rel="noopener noreferrer">https://example.com</a>."#
        );
    }

    #[test]
    fn a_bare_email_address_becomes_a_mailto_link() {
        let out = linkify_plain("write to support@example.com any time");
        assert_eq!(
            out,
            r#"write to <a href="mailto:support@example.com">support@example.com</a> any time"#
        );
    }

    #[test]
    fn plain_text_around_links_is_still_escaped() {
        let out = linkify_plain("<script>alert(1)</script> see https://example.com");
        assert!(!out.contains("<script>"));
        assert!(out.starts_with("&lt;script&gt;"));
    }

    #[test]
    fn text_with_no_links_is_returned_escaped_and_otherwise_unchanged() {
        let out = linkify_plain("just a plain note, nothing to click");
        assert_eq!(out, "just a plain note, nothing to click");
    }
}
