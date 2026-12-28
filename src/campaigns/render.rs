//! One campaign step, rendered for one recipient — the ONLY place a campaign message is composed.
//!
//! WHY THIS FILE EXISTS (kanban t_a43781bc). The runner used to build a campaign message by
//! replacing four merge fields and handing the result to the transport as PLAIN TEXT with no
//! branding: a review request (or any campaign) left with no workspace name, no logo and no accent
//! colour, and a step whose body was written as HTML was delivered as raw markup in the text part.
//! The PREVIEW an operator sees on the campaign screen and the message the runner actually sends now
//! come from this one function, so the two cannot disagree — a preview that is built by a second
//! renderer would be a claim about the mail rather than the mail.
//!
//! What it binds, and why each one:
//!   * `{{first_name}}` / `{{last_name}}` / `{{email}}` / `{{campaign}}` — the four fields the runner
//!     has always merged, unchanged.
//!   * `{{review_link}}` — the campaign's own `review_url`. The ask and the reminder therefore point
//!     at the same address, and the build door refuses a review sequence with no address rather than
//!     shipping a button that goes nowhere.
//!   * `{{brand_name}}` / `{{logo_url}}` — the workspace's own identity, resolved here so the copy
//!     can say "Thanks for choosing {{brand_name}}" without the operator typing it.
//!
//! The header is the workspace's own (logo + accent rule), falling back to the app wordmark for a
//! workspace that has configured none — the same `email::apply_branding` pass every transactional
//! message goes through, so a campaign cannot look like a different product.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::branding::Branding;

/// Where a workspace's public booking pages live. The same address the booking confirmation and the
/// manage-link mail already use, so `{{demo_link}}` points at the surface that is actually wired.
pub const BOOKING_PUBLIC_BASE: &str = "https://booking.coreswiftcrm.com";

/// One rendered campaign step, ready for the transport.
pub struct RenderedStep {
    pub step_order: i32,
    pub subject: String,
    /// The PLAIN-TEXT part. Carries the brand name and the body without markup.
    pub text: String,
    /// The HTML part: the workspace header, then the body. The compliance footer is appended by
    /// `communications::providers::deliver` (the one gate every message passes), not here.
    pub html: String,
    pub brand_name: String,
    pub logo_url: Option<String>,
    pub review_link: Option<String>,
}

/// The branding a campaign message renders with: the workspace's stored branding, or the app's own
/// wordmark when the workspace has configured none (a brand-new account still says who it is from).
pub async fn branding_for(db: &PgPool, tenant_id: Uuid) -> Branding {
    crate::branding::load(db, tenant_id)
        .await
        .unwrap_or_else(crate::email::default_branding)
}

/// True when a body was authored as markup. Used to decide whether the text part needs escaping into
/// HTML or the body IS the HTML.
pub(crate) fn looks_like_html(body: &str) -> bool {
    body.contains('<') && body.contains('>')
}

/// Turn a plain-text body into paragraphs of HTML. A body that already carries markup is passed
/// through untouched — the operator wrote what they meant.
pub(crate) fn to_html(body: &str) -> String {
    if looks_like_html(body) {
        return body.to_string();
    }
    let mut out = String::new();
    for para in body.split("\n\n") {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push_str("<p style=\"margin:0 0 14px\">");
        out.push_str(&crate::branding::escape_html(trimmed).replace('\n', "<br>"));
        out.push_str("</p>");
    }
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    out
}

/// The public address of the workspace's demo calendar — what `{{demo_link}}` binds to.
///
/// WHY A TOKEN AND NOT A PASTED URL (kanban t_188484de). Every reminder in a prospect journey has to
/// carry the booking link, and a body that hard-codes the address goes stale the moment the calendar
/// changes its slug or a second workspace runs the same copy. The step body says `{{demo_link}}` and
/// this resolver reads the workspace's own `demo` calendar ("SwiftSoftware Demo & Onboarding"), so one
/// template serves every workspace and the link is always the account's real booking page.
///
/// The `demo` calendar wins; a workspace that renamed its calendar still gets its FIRST active one, so
/// a reminder never renders an empty link. `None` means the workspace has no calendar at all.
pub async fn demo_link(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    let slug: Option<String> = sqlx::query_scalar(
        "SELECT slug FROM booking_calendars
          WHERE tenant_id = $1 AND is_active
          ORDER BY (slug = 'demo') DESC, created_at ASC
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    slug.map(|s| format!("{BOOKING_PUBLIC_BASE}/book/{s}"))
}

/// Finish one campaign message: fill the dotted token catalogue from the ONE Business Profile, then
/// append the signature the sequence named — or the workspace default (kanban t_f88afff0).
///
/// This is the campaign rung of the resolution chain: `email_campaigns.signature_id` beats the
/// default, and a missing row falls back. It runs at SEND (and at preview, which calls the same
/// function), never into the stored step copy, so changing the signature never rewrites history.
pub async fn finish_message(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
    contact: Option<&crate::merge_tokens::ContactVars>,
    text: String,
    html: String,
) -> (String, String) {
    let (text, html) = {
        let vars = crate::merge_tokens::build_vars(db, tenant_id, contact, &json!({})).await;
        let value = vars.to_value();
        let (text, _) = crate::merge_tokens::render(&text, &value);
        let (html, _) = crate::merge_tokens::render_html(&html, &value);
        (text, html)
    };

    let choice: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT signature_id FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    let (mut text, mut html) = (text, html);
    if let Some(row) = crate::signatures::resolve_chain(db, tenant_id, choice.flatten(), None)
        .await
        .ok()
        .flatten()
    {
        let logo = if row.show_logo {
            crate::signatures::url_logo(db, tenant_id).await
        } else {
            None
        };
        let vars = crate::merge_tokens::build_vars(db, tenant_id, contact, &json!({})).await;
        let value = vars.to_value();
        let rendered =
            crate::signatures::render_one_with_vars(db, tenant_id, &row, &value, logo).await;
        if !rendered.is_empty() {
            if !rendered.text.trim().is_empty() {
                text = format!("{}\n\n{}", text.trim_end(), rendered.text);
            }
            html = format!("{}{}", html, rendered.html);
        }
    }

    // THE CAMPAIGN TERMS SURFACE (fleet legal library plumbing, 2026-12-15): the ONE resolver,
    // `surface override -> campaign item override -> account default -> sample`, appended at SEND
    // and at preview (both call this function) so the two can never disagree.
    let overrides: Option<Value> = sqlx::query_scalar(
        "SELECT legal_overrides FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten();
    if let Ok(doc) = crate::legal_library::resolve_surface(
        db,
        tenant_id,
        "campaign_terms",
        overrides.as_ref(),
        true,
    )
    .await
    {
        let terms = doc.body.trim();
        if !terms.is_empty() {
            text = format!("{}\n\n{}", text.trim_end(), terms);
            html = format!(
                "{}<p style=\"font:12px/1.5 system-ui,-apple-system,sans-serif;color:#6b7280;margin:14px 0 0\">{}</p>",
                html,
                crate::branding::escape_html(terms).replace('\n', "<br>")
            );
        }
    }
    (text, html)
}

/// The branded header and the merge fields for one campaign message. `demo_link` is the workspace's
/// booking address as resolved by [`demo_link`]; the runner and the preview both pass the same value,
/// so a previewed reminder and a sent one cannot disagree about where the button goes.
pub fn compose(
    subject_template: &str,
    body_template: &str,
    campaign_name: &str,
    first: &str,
    last: &str,
    email: &str,
    review_url: Option<&str>,
    demo_url: Option<&str>,
    brand: &Branding,
) -> (String, String, String) {
    let vars = json!({
        "first_name": first,
        "last_name": last,
        "email": email,
        "campaign": campaign_name,
        "brand_name": brand.brand_name,
    });
    let text = crate::email::render_template(body_template, &vars);
    let html_inner = to_html(&text);
    compose_parts(
        subject_template,
        &text,
        &html_inner,
        campaign_name,
        first,
        last,
        email,
        review_url,
        demo_url,
        brand,
    )
}

/// Compose one campaign message from a body whose placeholders are ALREADY resolved: the plain
/// text part and the HTML inner part separately (kanban t_e85434ec — an IncentiveSwift campaign
/// placeholder becomes a real link in the HTML and "name (URL)" in the text, so the two parts
/// cannot be derived from one string any more). `compose` is this with `to_html(text)`.
#[allow(clippy::too_many_arguments)]
pub fn compose_parts(
    subject_template: &str,
    body_text: &str,
    html_inner: &str,
    campaign_name: &str,
    first: &str,
    last: &str,
    email: &str,
    review_url: Option<&str>,
    demo_url: Option<&str>,
    brand: &Branding,
) -> (String, String, String) {
    let logo_url = brand.resolve_logo_url(crate::email::APP_URL);
    let vars = json!({
        "first_name": first,
        "last_name": last,
        "email": email,
        "campaign": campaign_name,
        "brand_name": brand.brand_name,
        "logo_url": logo_url.clone().unwrap_or_default(),
        "review_link": review_url.unwrap_or(""),
        "demo_link": demo_url.unwrap_or(""),
    });
    let subject = crate::email::render_template(
        if subject_template.trim().is_empty() {
            campaign_name
        } else {
            subject_template
        },
        &vars,
    );
    let text = crate::email::render_template(body_text, &vars);
    let html_resolved = crate::email::render_template(html_inner, &vars);
    let (text, html, _) =
        crate::email::apply_branding_pub(Some(brand), &text, &html_resolved, true);
    (subject, text, html)
}

/// Render one step of one campaign for one contact, exactly as the runner will send it.
///
/// `Ok(None)` means the campaign, the step or the contact is not this workspace's — the caller
/// answers 404 rather than composing a message for a row it may not see.
pub async fn render_step(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
    step_order: i32,
    contact_id: Uuid,
) -> Result<Option<RenderedStep>, sqlx::Error> {
    let campaign: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, review_url FROM email_campaigns WHERE id = $1 AND tenant_id = $2",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((campaign_name, review_url)) = campaign else {
        return Ok(None);
    };

    let step: Option<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT id, subject, body FROM email_campaign_steps
          WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(campaign_id)
    .bind(step_order)
    .fetch_optional(db)
    .await?;
    let Some((step_id, subject, body)) = step else {
        return Ok(None);
    };

    let contact: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT first_name, last_name, email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((first, last, email)) = contact else {
        return Ok(None);
    };

    // IncentiveSwift campaigns picked into this step (kanban t_e85434ec): the preview resolves the
    // CURRENT name + URL exactly as the send does, and shows an ended campaign as ended instead of
    // a working link.
    let raw_body = body.as_deref().unwrap_or("");
    let resolved =
        crate::incentiveswift::render::resolve_step_links(db, tenant_id, step_id, raw_body).await;
    let preview_body = if resolved.issues.is_empty() {
        raw_body.to_string()
    } else {
        let mut b = raw_body.to_string();
        for issue in &resolved.issues {
            if let Some(lid) = issue.link_id {
                b = b.replace(
                    &crate::incentiveswift::render::token(lid),
                    &format!(
                        "{} (campaign ended — this message will not send)",
                        issue.campaign_name
                    ),
                );
            }
        }
        b
    };

    let brand = branding_for(db, tenant_id).await;
    let demo = demo_link(db, tenant_id).await;
    let (resolved_text, resolved_html) = if resolved.links.is_empty() {
        let t = preview_body.clone();
        let h = to_html(&t);
        (t, h)
    } else {
        (
            crate::incentiveswift::render::apply_text(&preview_body, &resolved.links, false),
            crate::incentiveswift::render::apply_html(&preview_body, &resolved.links),
        )
    };
    let (subject, text, html) = compose_parts(
        subject.as_deref().unwrap_or(&campaign_name),
        &resolved_text,
        &resolved_html,
        &campaign_name,
        first.as_deref().unwrap_or(""),
        last.as_deref().unwrap_or(""),
        email.as_deref().unwrap_or(""),
        review_url.as_deref(),
        demo.as_deref(),
        &brand,
    );
    // The signature this sequence carries, plus the dotted token catalogue (kanban t_f88afff0).
    let contact_vars = crate::merge_tokens::ContactVars::load(db, tenant_id, contact_id).await;
    // THE SUBJECT carries the same vocabulary as the body — the SEND path renders it with
    // `merge_tokens::render` (runner.rs), so the preview does too: an operator previewing a step
    // whose subject says `{{city}}` or `{{contact.first_name}}` sees the words the person receives,
    // never the raw token (kanban t_748ba6be).
    let subject = {
        let vars =
            crate::merge_tokens::build_vars(db, tenant_id, contact_vars.as_ref(), &json!({})).await;
        crate::merge_tokens::render(&subject, &vars.to_value()).0
    };
    let (text, html) = finish_message(
        db,
        tenant_id,
        campaign_id,
        contact_vars.as_ref(),
        text,
        html,
    )
    .await;

    Ok(Some(RenderedStep {
        step_order,
        subject,
        text,
        html,
        brand_name: brand.brand_name.clone(),
        logo_url: brand.resolve_logo_url(crate::email::APP_URL),
        review_link: review_url,
    }))
}

#[cfg(test)]
mod tests {
    use super::{compose, to_html};
    use crate::branding::Branding;

    fn brand() -> Branding {
        Branding {
            brand_name: "Northwind Studio".into(),
            brand_color: "#0f766e".into(),
            logo_url: "/api/branding/logo/abc".into(),
            ..Default::default()
        }
    }

    /// The defect: a review ask carried no workspace identity at all.
    #[test]
    fn a_review_request_carries_the_workspace_header_and_link() {
        let (subject, text, html) = compose(
            "{{first_name}}, how did we do?",
            "Hi {{first_name}},\n\nThanks for choosing {{brand_name}}. A short review helps:\n\n{{review_link}}",
            "Review request",
            "Ada",
            "Lovelace",
            "ada@example.invalid",
            Some("https://g.page/northwind/review"),
            None,
            &brand(),
        );
        assert_eq!(subject, "Ada, how did we do?");
        assert!(
            text.contains("Northwind Studio"),
            "brand name missing from text"
        );
        assert!(text.contains("https://g.page/northwind/review"));
        assert!(html.contains("Northwind Studio"));
        assert!(
            html.contains("<img"),
            "the workspace logo header is missing"
        );
        assert!(
            html.contains("#0f766e"),
            "the workspace accent colour is missing"
        );
        assert!(html.contains("https://g.page/northwind/review"));
        assert!(!html.contains("{{"), "an unbound merge tag shipped: {html}");
    }

    /// A body written as markup must not be escaped into visible tags in the HTML part.
    #[test]
    fn an_html_body_is_passed_through_not_escaped() {
        let html = to_html("<p>Hello <strong>there</strong></p>");
        assert_eq!(html, "<p>Hello <strong>there</strong></p>");
    }

    /// A blank review address must not render as a dead button.
    #[test]
    fn an_unset_review_link_binds_to_nothing_rather_than_a_placeholder() {
        let (_s, text, _h) = compose(
            "Hi",
            "Leave a review: {{review_link}}",
            "c",
            "A",
            "B",
            "a@b.c",
            None,
            None,
            &brand(),
        );
        assert!(!text.contains("{{review_link}}"));
        assert!(text.contains("Leave a review:"));
    }

    /// `{{demo_link}}` is the workspace's booking address, and an unbound one must not ship a brace.
    #[test]
    fn the_demo_link_token_binds_to_the_calendar_address() {
        let (_s, text, html) = compose(
            "A quick look?",
            "Hi {{first_name}},\n\nPick a time here:\n{{demo_link}}",
            "CoreSwift — Prospect Onboarding",
            "Ada",
            "Lovelace",
            "ada@example.invalid",
            None,
            Some("https://booking.coreswiftcrm.com/book/demo"),
            &brand(),
        );
        assert!(text.contains("https://booking.coreswiftcrm.com/book/demo"));
        assert!(html.contains("https://booking.coreswiftcrm.com/book/demo"));
        assert!(!text.contains("{{demo_link}}"));

        // No calendar on the account: the token is bound to nothing rather than mailed as braces.
        let (_s2, text2, _h2) = compose(
            "Hi",
            "Book: {{demo_link}}",
            "c",
            "A",
            "B",
            "a@b.c",
            None,
            None,
            &brand(),
        );
        assert!(!text2.contains("{{demo_link}}"));
    }
}
