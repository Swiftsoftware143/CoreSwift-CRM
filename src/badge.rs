//! The powered-by badge (ARCHITECTURE 4.18, kanban t_11f89f00).
//!
//! Every public page a customer publishes carries two DERIVED lines at the bottom:
//!
//! ```text
//! Powered by CoreSwift
//! Claim your free calendar
//! ```
//!
//! Both lines are derived, never typed: the product is the app serving the page, and the second
//! line names what the visitor just saw — a property of the SURFACE, so a calendar page can never
//! say "card". The second line links to the product's own signup page, which is how the marketing
//! works.
//!
//! # Removal is an ENTITLEMENT, checked here, on the server
//!
//! Free and entry plans keep the badge. Higher tiers carry `badge_removal: true` in their plan's
//! `features` blob (or a per-workspace `tenant_plans.feature_overrides` entry), and only then is the
//! badge absent. Because the public payload is built here, a customer cannot remove the badge by
//! hiding it in CSS, emptying a footer setting or painting it white — there is no client-side
//! setting to reach for. Asking to remove it without the entitlement is refused with a sentence
//! that names the plan which includes it.
//!
//! The check FAILS TOWARD SHOWING the badge: a read error or a workspace with no active plan reads
//! as "not entitled", because the badge is the default state of a free page. That is the opposite
//! of a fail-open money gate, and it is the honest direction for an attribution element.

use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The plan-feature key that carries the entitlement. Same key in `plans.features` and in
/// `tenant_plans.feature_overrides`, so an operator can grant or revoke it per workspace.
pub const BADGE_REMOVAL_KEY: &str = "badge_removal";

/// Where the badge's second line points: the product's own signup page (the fleet's marketing CTA).
pub const CLAIM_URL: &str = "https://app.coreswiftcrm.com/register/";

/// One public surface that carries the badge. The variant decides the second line, so the label is
/// a per-surface constant rather than a string typed at a call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The hosted calendar page and the booking page (`/b/<calendar>`, `/c/<slug>`).
    Calendar,
    /// The client portal (`/portal`) — the business's own clients open it.
    Portal,
    /// The support portal (`/s/<tenant>/support`) — a customer's customer opens it.
    Support,
    /// A shared monthly client report (`/api/public/growth/report/<token>`).
    Report,
}

impl Surface {
    /// The claim line for this surface — "Claim your free calendar" / "Claim your free CRM".
    pub fn claim_line(self) -> &'static str {
        match self {
            Surface::Calendar => "Claim your free calendar",
            Surface::Portal => "Claim your free CRM",
            Surface::Support => "Claim your free CRM",
            Surface::Report => "Claim your free CRM",
        }
    }

    /// The stable name the console and the tests use for this surface.
    pub fn key(self) -> &'static str {
        match self {
            Surface::Calendar => "calendar",
            Surface::Portal => "portal",
            Surface::Support => "support",
            Surface::Report => "report",
        }
    }
}

/// The marker a server-rendered public template carries where the badge goes. The renderer replaces
/// the WHOLE comment with [`footer_html`]'s markup (or nothing when the plan removed the badge).
///
/// A marker rather than a bare token on purpose: `public/support-portal.html` and
/// `public/client-portal.html` are also read straight from disk (the marketing roots publish the
/// support one), and an un-substituted `__TOKEN__` reaches a visitor as text — measured on this app
/// once already. An HTML comment is invisible when nothing substituted it.
pub const FOOTER_MARKER: &str = "<!--POWERED-BY-BADGE-->";

/// The ONE footer markup every SERVER-RENDERED public page paints.
///
/// Pages whose footer is painted client-side (the calendar and booking pages) receive the same
/// [`Badge`] as JSON and build their own two spans; this function is the server-rendered twin, so a
/// portal, a support page and a shared report all render the identical two lines and the identical
/// link. Styles are inline and contrast-checked against white: the accent on line two cannot be
/// white-on-white, and no tenant-controlled stylesheet is involved.
pub fn footer_html(badge: Option<&Badge>) -> String {
    let Some(b) = badge else {
        return String::new();
    };
    format!(
        "<div class=\"cs-powered-badge\" style=\"margin:28px auto 8px;text-align:center;\
         font:13px/1.5 -apple-system,'Segoe UI',Roboto,system-ui,sans-serif;color:#374151\">\
         <a href=\"{href}\" target=\"_blank\" rel=\"noopener\" \
         style=\"text-decoration:none;color:inherit;display:inline-block\">\
         <span style=\"display:block;font-size:12px;opacity:.75\">{line1}</span>\
         <span style=\"display:block;font-weight:600;color:#4f46e5\">{line2}</span>\
         </a></div>",
        href = b.href,
        line1 = b.line1,
        line2 = b.line2,
    )
}

/// The two derived lines plus the claim link, exactly as the public page renders them.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct Badge {
    pub line1: &'static str,
    pub line2: &'static str,
    pub href: &'static str,
}

/// The whole derivation, pure so it can be pinned by a test: `None` when the workspace's plan
/// includes removal, `Some(badge)` otherwise.
pub fn badge_for(entitled: bool, surface: Surface) -> Option<Badge> {
    if entitled {
        return None;
    }
    Some(Badge {
        line1: "Powered by CoreSwift",
        line2: surface.claim_line(),
        href: CLAIM_URL,
    })
}

/// JSON-ish truthiness for a feature value stored as text / JSONB. Anything unrecognised is false,
/// which keeps the badge on the page.
fn as_bool(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("true") | Some("t") | Some("1") | Some("yes") | Some("on")
    )
}

/// Is badge removal part of THIS workspace's plan right now?
///
/// Resolution order, most specific first — the same shape the rest of the app's feature reads use:
///   1. `tenant_plans.feature_overrides->>'badge_removal'` (a per-workspace grant/revoke)
///   2. the tenant's ACTIVE plan's `features->>'badge_removal'`
///   3. absent  ->  not entitled (the badge is shown)
///
/// A query error is not entitled, never an error page: a public calendar must render even if this
/// read fails, and the badge is the safe answer.
pub async fn removal_entitled(db: &PgPool, tenant_id: Uuid) -> bool {
    let value: Result<Option<String>, sqlx::Error> = sqlx::query_scalar(
        r#"
        SELECT COALESCE(
            (SELECT tp.feature_overrides->>'badge_removal'
               FROM tenant_plans tp
              WHERE tp.tenant_id = $1 AND tp.status = 'active'
              ORDER BY tp.created_at DESC
              LIMIT 1),
            (SELECT p.features->>'badge_removal'
               FROM tenant_plans tp
               JOIN plans p ON p.id = tp.plan_id
              WHERE tp.tenant_id = $1 AND tp.status = 'active'
              ORDER BY tp.created_at DESC
              LIMIT 1)
        )
        "#,
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await;
    match value {
        Ok(v) => as_bool(v.as_deref()),
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, "badge: entitlement read failed; showing the badge");
            false
        }
    }
}

/// The badge a public surface of this workspace carries, or `None` when its plan removed it.
pub async fn for_surface(db: &PgPool, tenant_id: Uuid, surface: Surface) -> Option<Badge> {
    badge_for(removal_entitled(db, tenant_id).await, surface)
}

/// The cheapest ACTIVE plan that includes removal — the plan a customer can move to, named in the
/// refusal so the sentence is actionable. `None` if no plan carries the entitlement yet.
pub async fn cheapest_plan_with_removal(db: &PgPool) -> Option<(String, f64)> {
    sqlx::query_as::<_, (String, f64)>(
        r#"
        SELECT name, price_monthly::float8
          FROM plans
         WHERE is_active
           AND COALESCE(features->>'badge_removal', 'false') = 'true'
         ORDER BY price_monthly ASC NULLS LAST
         LIMIT 1
        "#,
    )
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Turn badge removal ON (`remove = true`) or back OFF for this workspace, or refuse with the
/// sentence a customer reads when the plan does not include it.
///
/// Returns whether the badge is now SHOWN on the public pages (`true` = the free-page state).
pub async fn set_removal(db: &PgPool, tenant_id: Uuid, remove: bool) -> Result<bool, AppError> {
    if remove && !removal_entitled(db, tenant_id).await {
        let sentence = match cheapest_plan_with_removal(db).await {
            Some((name, price)) => format!(
                "Removing the \u{201c}Powered by CoreSwift\u{201d} badge is included on the {name} plan \
                 (${price:.0}/month). Upgrade to switch it off — until then it stays on your public pages."
            ),
            None => "Removing the \u{201c}Powered by CoreSwift\u{201d} badge is not included on your \
                     plan. Upgrade to switch it off."
                .to_string(),
        };
        return Err(AppError::UpgradeRequired(sentence));
    }

    // The override lives on the tenant's ACTIVE plan row, which is what `removal_entitled` reads
    // first. A workspace with no active plan row cannot carry an override — say so instead of
    // reporting a change that was written nowhere.
    let rows = sqlx::query(
        r#"
        UPDATE tenant_plans
           SET feature_overrides = jsonb_set(
                   COALESCE(feature_overrides, '{}'::jsonb),
                   '{badge_removal}',
                   to_jsonb($2::boolean),
                   true),
               updated_at = now()
         WHERE tenant_id = $1 AND status = 'active'
        "#,
    )
    .bind(tenant_id)
    .bind(remove)
    .execute(db)
    .await?
    .rows_affected();

    if rows == 0 {
        return Err(AppError::BadRequest(
            "This workspace has no active plan, so the badge setting cannot be changed here."
                .to_string(),
        ));
    }
    Ok(!remove)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_plan_keeps_the_badge_with_both_derived_lines() {
        let b = badge_for(false, Surface::Calendar).expect("a free page carries the badge");
        assert_eq!(b.line1, "Powered by CoreSwift");
        assert_eq!(b.line2, "Claim your free calendar");
        assert_eq!(b.href, CLAIM_URL);
    }

    #[test]
    fn a_plan_that_includes_removal_carries_no_badge() {
        assert!(badge_for(true, Surface::Calendar).is_none());
    }

    #[test]
    fn the_claim_line_is_a_property_of_the_surface_not_a_typed_string() {
        // Pinned per surface: adding a further public renderer means adding its own arm here, so a
        // calendar page can never say "card" and a support page can never say "calendar".
        assert_eq!(Surface::Calendar.claim_line(), "Claim your free calendar");
        assert_eq!(Surface::Calendar.key(), "calendar");
        assert_eq!(Surface::Portal.claim_line(), "Claim your free CRM");
        assert_eq!(Surface::Portal.key(), "portal");
        assert_eq!(Surface::Support.claim_line(), "Claim your free CRM");
        assert_eq!(Surface::Support.key(), "support");
        assert_eq!(Surface::Report.claim_line(), "Claim your free CRM");
        assert_eq!(Surface::Report.key(), "report");
        // No two surfaces can share a key — the console maps a surface to one row by key.
        let keys = [
            Surface::Calendar.key(),
            Surface::Portal.key(),
            Surface::Support.key(),
            Surface::Report.key(),
        ];
        let mut sorted = keys;
        sorted.sort_unstable();
        for pair in sorted.windows(2) {
            assert_ne!(pair[0], pair[1], "surface keys must be unique");
        }
    }

    #[test]
    fn every_server_rendered_surface_paints_both_lines_and_the_link() {
        for surface in [
            Surface::Calendar,
            Surface::Portal,
            Surface::Support,
            Surface::Report,
        ] {
            let badge = badge_for(false, surface);
            let html = footer_html(badge.as_ref());
            assert!(
                html.contains("Powered by CoreSwift"),
                "{} must carry line one: {html}",
                surface.key()
            );
            assert!(
                html.contains(surface.claim_line()),
                "{} must carry its own claim line: {html}",
                surface.key()
            );
            assert!(
                html.contains(CLAIM_URL),
                "{} must link to the claim page: {html}",
                surface.key()
            );
        }
    }

    #[test]
    fn a_plan_with_removal_paints_no_footer_at_all() {
        let gone = badge_for(true, Surface::Portal);
        assert!(gone.is_none());
        assert_eq!(footer_html(gone.as_ref()), "");
    }

    #[test]
    fn the_marker_is_an_html_comment_so_an_unsubstituted_template_shows_no_token() {
        assert!(FOOTER_MARKER.starts_with("<!--") && FOOTER_MARKER.ends_with("-->"));
        assert!(!FOOTER_MARKER.contains("__"), "{FOOTER_MARKER}");
    }

    #[test]
    fn feature_values_are_read_conservatively() {
        for yes in ["true", "TRUE", " t ", "1", "yes", "on"] {
            assert!(as_bool(Some(yes)), "{yes} should read as entitled");
        }
        for no in ["false", "", "0", "no", "off", "garbage"] {
            assert!(!as_bool(Some(no)), "{no} should read as not entitled");
        }
        assert!(!as_bool(None));
    }
}
