//! THE OUTBOUND GUARD (kanban t_0a9c4d69, Card 18) — what the campaign runner asks before a step
//! leaves the building.
//!
//! Three refusals, all on the real send path (`campaigns::runner::run_due`):
//!
//! * **Pause** — the message carries wiring / bank-account instructions (Real estate) or private
//!   health, prescription or case details (Health, Law, Pharmacy). The step is flagged
//!   (`guard_issue`), the enrolment is paused, the campaign is paused and the account is told.
//! * **Wait** — a review request while the customer has an open problem (an open support ticket),
//!   and a GENERAL sales follow-up while an INDUSTRY sales playbook is already running for that
//!   contact. The step is left due and re-checked on the next tick: it is held, never dropped.
//! * **Allow** — everything else, including every campaign that was not installed from the library.

use sqlx::PgPool;
use uuid::Uuid;

use super::catalog;
use super::filter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outbound {
    Allow,
    /// Refused by a content guard: the runner flags the step and pauses the campaign.
    Pause(String),
    /// Held for now: the condition clears (problem fixed / industry run ends) and it sends.
    Wait(&'static str),
}

struct InstalledPlaybook {
    industry: String,
    presets: String,
    category: String,
}

async fn installed_playbook(
    db: &PgPool,
    tenant: Uuid,
    campaign_id: Uuid,
) -> Result<Option<InstalledPlaybook>, sqlx::Error> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT p.industry, p.presets, p.category \
           FROM library_installs i JOIN library_playbooks p ON p.code = i.playbook_code \
          WHERE i.tenant_id = $1 AND i.campaign_id = $2",
    )
    .bind(tenant)
    .bind(campaign_id)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(industry, presets, category)| InstalledPlaybook {
        industry,
        presets,
        category,
    }))
}

/// Does this contact have an open problem? A support ticket that is not closed or solved.
pub async fn has_open_problem(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tickets \
                        WHERE tenant_id = $1 AND contact_id = $2 \
                          AND lower(COALESCE(status, 'new')) NOT IN ('closed', 'solved', 'resolved'))",
    )
    .bind(tenant)
    .bind(contact_id)
    .fetch_one(db)
    .await
}

/// Is an industry sales playbook already running for this contact (another active campaign)?
async fn industry_sales_running(
    db: &PgPool,
    tenant: Uuid,
    contact_id: Uuid,
    except_campaign: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
            SELECT 1 FROM email_campaign_enrollments e \
              JOIN email_campaigns c ON c.id = e.campaign_id AND c.status = 'active' \
              JOIN library_installs li ON li.campaign_id = e.campaign_id AND li.tenant_id = e.tenant_id \
              JOIN library_playbooks lp ON lp.code = li.playbook_code \
             WHERE e.tenant_id = $1 AND e.entity_type = 'contact' AND e.entity_id = $2 \
               AND e.status = 'active' AND e.campaign_id <> $3 \
               AND lp.category <> $4 \
               AND (lp.presets ILIKE '%New lead follow-up%' OR lp.presets ILIKE '%Quote follow-up%'))",
    )
    .bind(tenant)
    .bind(contact_id)
    .bind(except_campaign)
    .bind(catalog::GENERAL_CATEGORY)
    .fetch_one(db)
    .await
}

/// The one question the runner asks about a due step.
pub async fn outbound_check(
    db: &PgPool,
    tenant: Uuid,
    campaign_id: Uuid,
    contact_id: Uuid,
    subject: &str,
    body: &str,
) -> Result<Outbound, sqlx::Error> {
    let Some(pb) = installed_playbook(db, tenant, campaign_id).await? else {
        return Ok(Outbound::Allow);
    };

    // 1. Content guards (wire fraud, private details) — the CURRENT wording, so an edit is caught.
    if let Some(issue) = filter::content_issue(&pb.industry, subject, body) {
        return Ok(Outbound::Pause(issue));
    }

    // 2. A review request never goes out while a problem is open.
    if filter::is_review_request(&pb.presets) && has_open_problem(db, tenant, contact_id).await? {
        return Ok(Outbound::Wait(
            "the customer has an open problem — the review request waits until it is fixed",
        ));
    }

    // 3. One sales follow-up at a time: an industry playbook runs, and a general one waits.
    if filter::is_sales_types(&pb.presets)
        && pb.category == catalog::GENERAL_CATEGORY
        && industry_sales_running(db, tenant, contact_id, campaign_id).await?
    {
        return Ok(Outbound::Wait(
            "an industry playbook is already following up with this lead — the general follow-up waits",
        ));
    }

    Ok(Outbound::Allow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_general_follow_up_is_the_one_that_waits() {
        // The rule text is the contract: only a general category sales playbook waits.
        assert_eq!(catalog::GENERAL_CATEGORY, "Any business");
        assert!(filter::is_sales_types("New lead follow-up"));
        assert!(filter::is_sales_types(
            "Quote follow-up, After-sale follow-up"
        ));
        assert!(!filter::is_sales_types("Appointment reminder"));
    }
}
