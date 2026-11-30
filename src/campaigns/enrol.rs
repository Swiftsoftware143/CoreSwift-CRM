//! A tag assignment ENROLS the contact into every campaign that names that tag.
//!
//! Why this file exists (kanban t_e4e903cf, measured 2026-11-30): the rest of the campaign engine was
//! real — 19 campaigns, 17 steps with `delay_days`, a runner that ticks and sends, a per-campaign
//! opt-out the unsubscribe page records — but the TAG TRIGGER was inert. `email_campaign_triggers`
//! rows were saved, listed and deleted by the campaigns handlers and read by NOTHING, so the product
//! promise "tag a lead and the sequence starts" was false: assigning a tag enrolled nobody (live
//! counts at the time of the fix: 0 triggers, 0 enrolments, 97 tag assignments).
//!
//! WHERE IT IS CALLED. Not from a handler — from `automation::engine::fire_tag_trigger`, the single
//! fan-out point that every *caller-requested* tag assignment in the app already goes through
//! (`POST /api/tags/assign`, the webhook tag actions, the hub lead intake, the satellite capture sync,
//! the cross-app tag sync, the internal assign door, booking capture, the deal writers). One hook
//! there covers all of them and cannot drift as writers are added. The three rule/scoring ACTION sites
//! that deliberately do not call `fire_tag_trigger` (they would re-enter the automation evaluator) call
//! this function DIRECTLY: campaign enrolment writes one enrolment row and never re-enters a rule, so
//! there is no chain to worry about, and a tag applied by a rule still starts its sequences.
//!
//! The rules, and every one of them mirrors the manual `POST /api/campaigns/{id}/enrol` door so the
//! two doors cannot disagree:
//!
//!  1. **Only a CONTACT can be enrolled.** A campaign addresses a mailbox; a company or deal row has
//!     none, and the runner refuses anything that is not a contact.
//!  2. **The contact must be this account's, and carry a usable address.** The tenant comes from the
//!     assignment, never from a caller-supplied value.
//!  3. **Only an ACTIVE campaign enrols.** A draft or paused campaign sends nothing, so enrolling into
//!     it would look like a success and never mail.
//!  4. **An opt-out is honoured before the row is written.** An address that stopped THIS campaign, or
//!     is suppressed account-wide for bulk mail, is not enrolled at all — re-adding them is exactly
//!     the "we stopped it, then it started again" experience that turns a complaint into a blocklisting.
//!  5. **One enrolment per contact per campaign.** Re-assigning the same tag inserts nothing; the row
//!     that is already there (active, completed or unsubscribed) is the answer, and the unique index in
//!     `migrations/230_…` makes that true under two simultaneous assignments as well.

use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::mail_compliance;

/// Enrol `entity_id` into every active campaign whose tag trigger names `tag_id`.
///
/// Returns how many enrolment rows were actually CREATED — `Ok(0)` is the honest answer for "no
/// matching campaign", "already enrolled", "opted out" and "not a contact" alike, and the caller logs a
/// number rather than a guess.
///
/// A database failure is returned as an `Err`, never folded into that zero: this feature's whole
/// defect was a write nothing read, and a swallowed error would look exactly like it again.
pub async fn enrol_for_tag(
    db: &PgPool,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    tag_id: Uuid,
) -> Result<usize, sqlx::Error> {
    // RULE 1: a campaign addresses a CONTACT, and only a contact.
    if entity_type != "contact" {
        return Ok(0);
    }

    // RULE 2 is checked inside `enrol_into_campaign` (the single writer), so every door — this one
    // and the engagement triggers — refuses an address mail could not reach.

    // RULE 3: the campaigns that name this tag and are live.
    let campaigns = sqlx::query_scalar::<_, Uuid>(
        "SELECT c.id
           FROM email_campaign_triggers t
           JOIN email_campaigns c ON c.id = t.campaign_id
          WHERE t.tag_id = $1
            AND t.trigger_type = 'tag_assigned'
            AND c.tenant_id = $2
            AND c.status = 'active'",
    )
    .bind(tag_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let mut created = 0usize;

    for campaign_id in campaigns {
        if enrol_into_campaign(db, tenant_id, entity_id, campaign_id).await? {
            created += 1;
        }
    }

    Ok(created)
}

/// Enrol ONE contact into ONE campaign, or answer `false` when the rules say no.
///
/// This is the single writer the tag trigger and the engagement triggers (open / click / reply /
/// silence) both go through, so a sequence started by "they opened the mail" cannot disagree with
/// the same campaign started by a tag. Rules 2, 4 and 5 of `enrol_for_tag`, in the same order.
pub async fn enrol_into_campaign(
    db: &PgPool,
    tenant_id: Uuid,
    entity_id: Uuid,
    campaign_id: Uuid,
) -> Result<bool, sqlx::Error> {
    // RULE 2: the person, this account's row, with an address mail could actually reach.
    let address = sqlx::query_scalar::<_, Option<String>>(
        "SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(entity_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?
    .flatten();

    let Some(address) = address.filter(|a| a.contains('@')) else {
        return Ok(false);
    };

    // RULE 3: only an ACTIVE campaign of THIS account enrols.
    let live: bool = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM email_campaigns
              WHERE id = $1 AND tenant_id = $2 AND status = 'active'
         )",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_one(db)
    .await?;
    if !live {
        return Ok(false);
    }

    // RULE 4a: this campaign's own opt-out.
    if mail_compliance::campaign_opted_out(db, tenant_id, &address, campaign_id).await {
        return Ok(false);
    }
    // RULE 4b: the account-wide suppression list, for the class a campaign sends in.
    if mail_compliance::suppression(db, tenant_id, &address, mail_compliance::CLASS_BULK)
        .await
        .is_some()
    {
        return Ok(false);
    }

    // RULE 5, first half: the row that already exists is the answer (any status — a completed,
    // stopped or unsubscribed enrolment must not be restarted by a second trigger).
    let already: bool = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM email_campaign_enrollments
              WHERE campaign_id = $1 AND entity_type = 'contact' AND entity_id = $2
         )",
    )
    .bind(campaign_id)
    .bind(entity_id)
    .fetch_one(db)
    .await?;
    if already {
        return Ok(false);
    }

    // A campaign with no steps has nothing to send; the manual door refuses this too.
    let total_steps: i64 = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM email_campaign_steps WHERE campaign_id = $1",
    )
    .bind(campaign_id)
    .fetch_one(db)
    .await?;
    if total_steps == 0 {
        return Ok(false);
    }

    // The manual door's own arithmetic: `current_step` counts the steps ALREADY SENT, so a new
    // enrolment starts at 0 and the FIRST step's delay schedules the first send.
    let first_delay: Option<i32> = sqlx::query_scalar::<_, i32>(
        "SELECT delay_days FROM email_campaign_steps
          WHERE campaign_id = $1 ORDER BY step_order LIMIT 1",
    )
    .bind(campaign_id)
    .fetch_optional(db)
    .await?;
    let next_send = Utc::now() + Duration::days(first_delay.unwrap_or(0).max(0) as i64);

    // RULE 5, second half: the database refuses a second row even if two triggers race.
    let inserted = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO email_campaign_enrollments
             (id, campaign_id, entity_type, entity_id, current_step, total_steps, status, next_send_at)
           VALUES ($1, $2, 'contact', $3, 0, $4, 'active', $5)
           ON CONFLICT DO NOTHING
           RETURNING id"#,
    )
    .bind(Uuid::new_v4())
    .bind(campaign_id)
    .bind(entity_id)
    .bind(total_steps as i32)
    .bind(next_send)
    .fetch_optional(db)
    .await?;

    if inserted.is_some() {
        tracing::info!(
            campaign = %campaign_id,
            contact = %entity_id,
            "contact enrolled into a campaign"
        );
    }
    Ok(inserted.is_some())
}
