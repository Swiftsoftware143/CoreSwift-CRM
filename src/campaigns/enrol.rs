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
//!  1. **Only a CONTACT can be enrolled.** A campaign addresses a person; a company or deal row has
//!     no mailbox or phone of its own, and the runner refuses anything that is not a contact.
//!  2. **The contact must be this account's, and carry what the arm's steps need to reach them.**
//!     A mail step needs a mailbox, a text step needs a phone number; a campaign made only of texts
//!     accepts a phone-only lead. The tenant comes from the assignment, never from a caller-supplied
//!     value.
//!  3. **Only an ACTIVE campaign enrols.** A draft or paused campaign sends nothing, so enrolling into
//!     it would look like a success and never mail.
//!  4. **An opt-out is honoured before the row is written.** An address that stopped THIS campaign, or
//!     is suppressed account-wide for bulk mail, is not enrolled at all — re-adding them is exactly
//!     the "we stopped it, then it started again" experience that turns a complaint into a blocklisting.
//!  5. **One enrolment per contact per campaign.** Re-assigning the same tag inserts nothing; the row
//!     that is already there (active, completed or unsubscribed) is the answer, and the unique index in
//!     `migrations/230_…` makes that true under two simultaneous assignments as well.

use chrono::{DateTime, Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::mail_compliance;

/// The three arms a journey can hold (migration 260). A campaign's steps are numbered across all of
/// them, but an enrolment walks ONE arm: the ladder counts its own steps, the booking arm starts on a
/// confirmed booking and the no-show arm only when an operator records that the demo was missed.
const PHASE_LADDER: &str = "ladder";
const PHASE_POST_BOOKING: &str = "post_booking";
const PHASE_POST_NOSHOW: &str = "post_noshow";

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
    // AN UNRELEASED IMPORT HOLDS ITS CONTACTS AND TAGS (importer INSTALL.md "Keep automations
    // quiet"): a tag an import added (or a held contact) starts no campaign sequence.
    if sqlx::query_scalar::<_, bool>("SELECT import_on_hold($1, $2)")
        .bind(entity_id)
        .bind(tag_id)
        .fetch_one(db)
        .await?
    {
        return Ok(0);
    }

    // RULE 2 is checked inside `enrol_into_campaign` (the single writer), so every door — this one
    // and the engagement triggers — refuses a contact the arm's channels could not reach.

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
    enrol_into_phase(db, tenant_id, entity_id, campaign_id, PHASE_LADDER, None).await
}

/// Enrol ONE contact into ONE ARM of ONE campaign — the single write every door goes through.
///
/// `phase` names the arm (the day-delay ladder, the confirmation arm, the re-book arm) and `anchor_at`
/// carries the booked slot when a step of that arm counts its delay from it. The rules are the same
/// five as [`enrol_for_tag`], with the one-enrolment rule scoped to the ARM: a contact who finished
/// the ladder and booked must be able to enter the confirmation arm of the SAME campaign, and a later
/// no-show must be able to enter its own.
pub async fn enrol_into_phase(
    db: &PgPool,
    tenant_id: Uuid,
    entity_id: Uuid,
    campaign_id: Uuid,
    phase: &str,
    anchor_at: Option<DateTime<Utc>>,
) -> Result<bool, sqlx::Error> {
    // RULE 2: the person — this account's row, carrying what THIS ARM's steps need to reach them.
    // A campaign made entirely of texts must accept a phone-only lead (a missed-call or dispatcher
    // lead is exactly who a text sequence is for), so the requirement follows the arm's channels:
    // mail needs a mailbox, a text needs a number. The manual door reads the same two flags, so the
    // two doors cannot disagree.
    let contact: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT email, phone FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(entity_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    let Some((maybe_email, maybe_phone)) = contact else {
        return Ok(false);
    };
    // NEVER MESSAGE A BID CONTACT (kanban t_60eb93ed, Card 17): a person connected to a government
    // bid is not enrolled in an automated sequence at all, so no step of it can ever reach them
    // (mail OR text). The reason is the same sentence the message-cap gate holds with.
    if crate::bids::service::messaging_block(db, tenant_id, entity_id)
        .await
        .is_some()
    {
        return Ok(false);
    }
    let address = maybe_email.filter(|a| a.contains('@'));
    let has_phone = maybe_phone
        .as_deref()
        .map(str::trim)
        .is_some_and(|p| !p.is_empty());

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

    // What this ARM needs: its length (an empty arm has nothing to send — the manual door refuses it
    // too; counted per PHASE so the booking arm's slots never inflate the ladder's length) and whether
    // any of its steps is mail and any is a text.
    let (total_steps, needs_email, needs_sms): (i64, bool, bool) = sqlx::query_as(
        "SELECT count(*),
                COALESCE(bool_or(channel = 'email'), false),
                COALESCE(bool_or(channel = 'sms'), false)
           FROM email_campaign_steps
          WHERE campaign_id = $1 AND phase = $2",
    )
    .bind(campaign_id)
    .bind(phase)
    .fetch_one(db)
    .await?;
    if total_steps == 0 {
        return Ok(false);
    }
    if needs_email && address.is_none() {
        return Ok(false);
    }
    if needs_sms && !has_phone {
        return Ok(false);
    }

    // RULE 4a/4b: an opt-out is recorded against an ADDRESS, so there is nothing to look up for a
    // phone-only lead; the runner applies the same address-keyed rule at send time for anyone who
    // has one, and the per-campaign choice stays a note the runner reads.
    if let Some(address) = address.as_deref() {
        if mail_compliance::campaign_opted_out(db, tenant_id, address, campaign_id).await {
            return Ok(false);
        }
        // RULE 4b: the account-wide suppression list, for the class a campaign sends in.
        if mail_compliance::suppression(db, tenant_id, address, mail_compliance::CLASS_BULK)
            .await
            .is_some()
        {
            return Ok(false);
        }
    }

    // RULE 5, first half: the row that already exists is the answer (any status — a completed,
    // stopped or unsubscribed enrolment must not be restarted by a second trigger).
    let already: bool = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM email_campaign_enrollments
              WHERE campaign_id = $1 AND entity_type = 'contact' AND entity_id = $2 AND phase = $3
         )",
    )
    .bind(campaign_id)
    .bind(entity_id)
    .bind(phase)
    .fetch_one(db)
    .await?;
    if already {
        return Ok(false);
    }

    // The manual door's own arithmetic: `current_step` counts the steps ALREADY SENT, so a new
    // enrolment starts at 0 and the FIRST step's delay schedules the first send.
    let first_delay: Option<i32> = sqlx::query_scalar::<_, i32>(
        "SELECT delay_days FROM email_campaign_steps
          WHERE campaign_id = $1 AND phase = $2 ORDER BY step_order LIMIT 1",
    )
    .bind(campaign_id)
    .bind(phase)
    .fetch_optional(db)
    .await?;
    let next_send = Utc::now() + Duration::days(first_delay.unwrap_or(0).max(0) as i64);

    // RULE 5, second half: the database refuses a second row even if two triggers race.
    let inserted = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO email_campaign_enrollments
             (id, campaign_id, entity_type, entity_id, current_step, total_steps, status, next_send_at,
              phase, anchor_at)
           VALUES ($1, $2, 'contact', $3, 0, $4, 'active', $5, $6, $7)
           ON CONFLICT DO NOTHING
           RETURNING id"#,
    )
    .bind(Uuid::new_v4())
    .bind(campaign_id)
    .bind(entity_id)
    .bind(total_steps as i32)
    .bind(next_send)
    .bind(phase)
    .bind(anchor_at)
    .fetch_optional(db)
    .await?;

    if inserted.is_some() {
        tracing::info!(
            campaign = %campaign_id,
            contact = %entity_id,
            "contact enrolled into a campaign"
        );
        // The runner sleeps on a signal with a 60-second ceiling. A tag assignment happens INSIDE
        // the operator's request, so the first step must go out now, not on the next tick
        // (kanban t_f5c0295c). Waking is safe: `run_due` claims its rows, so a wake and a tick
        // cannot both send.
        super::wake_runner();
    }
    Ok(inserted.is_some())
}

/// ── A WON DEAL ASKS FOR A REVIEW (kanban t_a43781bc) ───────────────────────────────────────────
///
/// The sequence engine could already branch on opens/clicks/replies and stop on a reply, but nothing
/// in the product turned "this deal is won" into "ask this person how we did" — an operator had to
/// remember to enrol the contact by hand, so the ask happened for the deals somebody thought of.
///
/// This is the trigger, and it obeys the same five rules as the tag trigger because it goes through
/// the same single writer ([`enrol_into_campaign`]): a campaign must be ACTIVE, the contact must be
/// this workspace's with what the arm's steps need to reach them, an opt-out is honoured before the
/// row is written, and one contact is enrolled once per campaign. A replayed win therefore enrols
/// nobody twice.
pub async fn enrol_for_deal_won(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let campaigns = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM email_campaigns
          WHERE tenant_id = $1 AND status = 'active' AND enrol_on_deal_won
          ORDER BY created_at",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let mut created = 0usize;
    for campaign_id in campaigns {
        if enrol_into_campaign(db, tenant_id, contact_id, campaign_id).await? {
            created += 1;
        }
    }
    Ok(created)
}

/// Read the deal, and enrol its contact when the deal is actually WON.
///
/// A deal with no contact has nobody to ask — that is `Ok(0)`, not an error: a workspace-level deal
/// (a walk-in sale) is a real shape and there is no mailbox to write to.
pub async fn on_deal_won(
    db: &PgPool,
    tenant_id: Uuid,
    opportunity_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let row: Option<(bool, Option<Uuid>)> = sqlx::query_as(
        "SELECT is_won, contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2",
    )
    .bind(opportunity_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;

    match row {
        Some((true, Some(contact_id))) => enrol_for_deal_won(db, tenant_id, contact_id).await,
        _ => Ok(0),
    }
}

/// The call-site shape: never fails the write that made the deal won, and logs a real number.
///
/// A campaign enrolment is a side effect of closing a deal; the close must not be refused because a
/// sequence could not be started. A failure is recorded (not swallowed into a zero) so a broken
/// trigger is visible in the log instead of looking like "nobody was supposed to be asked".
pub async fn fire_deal_won(db: &PgPool, tenant_id: Uuid, opportunity_id: Uuid) {
    // A WON DEAL IS A PURCHASE (kanban t_7b2f3629): if the buyer arrived through someone's personal
    // referral link, the referrer earns their one reward. Best effort — the close must not fail
    // because a reward could not be written.
    if let Ok(Some(contact_id)) = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT contact_id FROM opportunities WHERE id = $1 AND tenant_id = $2 AND is_won = true",
    )
    .bind(opportunity_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    {
        if let Some(cid) = contact_id {
            let evidence = format!("deal:{opportunity_id}");
            if let Err(e) =
                crate::referrals::service::on_event(db, tenant_id, cid, "buys", &evidence).await
            {
                tracing::warn!(deal = %opportunity_id, error = %e,
                    "the referral reward for this won deal could not be written");
            }
        }
    }
    match on_deal_won(db, tenant_id, opportunity_id).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            tenant = %tenant_id,
            deal = %opportunity_id,
            enrolments = n,
            "a won deal started the review-request sequence"
        ),
        Err(e) => tracing::warn!(
            tenant = %tenant_id,
            deal = %opportunity_id,
            error = %e,
            "a won deal could not enrol its contact into a review sequence"
        ),
    }
}

/// ── THE BOOKING CHAIN (kanban t_7ddbd0c4) ──────────────────────────────────────────────────────
///
/// A prospect is chased until they book. The instant a booking is CONFIRMED the chase must end and
/// the confirmed sequence must begin — event-driven from the booking's own confirmation, never a
/// nightly sweep, because a sweep can mail "book a demo" minutes after the person booked.
///
/// Both arms resolve the CONTACT the same way: the order's own `contact_id` when the writer filled
/// it, otherwise the contact this workspace holds for the buyer's address. A synthetic probe
/// booking deliberately has no contact, and that is `Ok(0)` — not an error.
async fn order_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Option<Uuid>,
    email: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    if let Some(id) = contact_id {
        return Ok(Some(id));
    }
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contacts
          WHERE tenant_id = $1 AND lower(email) = lower($2)
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(email)
    .fetch_optional(db)
    .await
}

/// Read the order's tenant, buyer address, contact and booked slot without trusting a caller.
///
/// The slot is what a `booking_start`-anchored step counts its delay from ("the day before your
/// call"), so it is read here, from the booking's own row, and never from the request.
async fn load_order(
    db: &PgPool,
    order_id: Uuid,
) -> Result<Option<(Uuid, Option<Uuid>, String, Option<DateTime<Utc>>)>, sqlx::Error> {
    let head: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT tenant_id, contact_id, customer_email FROM booking_orders WHERE id = $1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await?;
    let Some((tenant_id, contact_id, email)) = head else {
        return Ok(None);
    };
    let slot: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT starts_at FROM booking_bookings
          WHERE order_id = $1
          ORDER BY created_at DESC
          LIMIT 1",
    )
    .bind(order_id)
    .fetch_optional(db)
    .await?
    .flatten();
    Ok(Some((tenant_id, contact_id, email, slot)))
}

/// The JOURNEY this contact was being chased in, restricted to campaigns that actually carry the arm
/// we are about to enter.
///
/// The most recently started enrolment wins, so the confirmation follows the chase that just produced
/// the booking — one confirmation, never one per product the person was ever tagged for. `None` means
/// the person booked cold (no chase) or this account still keeps its booking arms in a separate
/// campaign (a campaign with no `post_booking` steps of its own).
async fn journey_with_arm(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    phase: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT e.campaign_id
           FROM email_campaign_enrollments e
           JOIN email_campaigns c ON c.id = e.campaign_id
          WHERE c.tenant_id = $1
            AND c.status = 'active'
            AND e.entity_type = 'contact'
            AND e.entity_id = $2
            AND EXISTS (
                SELECT 1 FROM email_campaign_steps s
                 WHERE s.campaign_id = c.id AND s.phase = $3
            )
          ORDER BY e.started_at DESC
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(phase)
    .fetch_optional(db)
    .await
}

/// A booking was CONFIRMED: stop the reminder ladders, then enter the confirmed sequence.
///
/// Returns `(stopped, enrolled)` so the caller logs real numbers. The same rules as every other
/// enrolment door are enforced inside [`enrol_into_campaign`] — an inactive campaign, an opt-out or
/// an existing enrolment enrols nobody twice.
pub async fn on_booking_confirmed(
    db: &PgPool,
    order_id: Uuid,
) -> Result<(u64, usize), sqlx::Error> {
    let Some((tenant_id, contact_id, email, slot)) = load_order(db, order_id).await? else {
        return Ok((0, 0));
    };
    let Some(contact_id) = order_contact(db, tenant_id, contact_id, &email).await? else {
        return Ok((0, 0));
    };

    // 1. The chase that produced this booking is over. `stopped` is its own status: the sequence did
    //    not complete and it was not unsubscribed — the event it was chasing happened. Only the LADDER
    //    is stopped: a booking arm that is already in flight is the confirmation itself.
    let stopped = sqlx::query(
        "UPDATE email_campaign_enrollments e
            SET status = 'stopped', stop_reason = 'booking_confirmed',
                completed_at = now(), branch_from_step = NULL
           FROM email_campaigns c
          WHERE e.campaign_id = c.id
            AND c.tenant_id = $1
            AND c.stop_on_booking
            AND e.entity_type = 'contact'
            AND e.entity_id = $2
            AND e.status = 'active'
            AND e.phase = 'ladder'",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .execute(db)
    .await?
    .rows_affected();

    // 2. The confirmation. A journey that carries its own booking arm gets it — entered on the slot
    //    so "the day before" is the day before the CALL. An account still keeping its confirmation in
    //    a separate campaign keeps working: that campaign has no booking arm, so the fallback below
    //    enrols it exactly as before.
    let mut enrolled = 0usize;
    match journey_with_arm(db, tenant_id, contact_id, PHASE_POST_BOOKING).await? {
        Some(campaign_id) => {
            if enrol_into_phase(
                db,
                tenant_id,
                contact_id,
                campaign_id,
                PHASE_POST_BOOKING,
                slot,
            )
            .await?
            {
                enrolled += 1;
            }
        }
        None => {
            let campaigns = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM email_campaigns
                  WHERE tenant_id = $1 AND status = 'active' AND enrol_on_booking
                  ORDER BY created_at",
            )
            .bind(tenant_id)
            .fetch_all(db)
            .await?;
            for campaign_id in campaigns {
                if enrol_into_campaign(db, tenant_id, contact_id, campaign_id).await? {
                    enrolled += 1;
                }
            }
        }
    }

    if stopped > 0 || enrolled > 0 {
        tracing::info!(
            tenant = %tenant_id,
            order = %order_id,
            contact = %contact_id,
            stopped,
            enrolled,
            "a confirmed booking stopped the reminder chase and started the confirmed sequence"
        );
    }
    Ok((stopped, enrolled))
}

/// An operator recorded a NO-SHOW: one re-book follow-up, never the whole ladder again.
pub async fn on_booking_no_show(db: &PgPool, order_id: Uuid) -> Result<usize, sqlx::Error> {
    let Some((tenant_id, contact_id, email, _slot)) = load_order(db, order_id).await? else {
        return Ok(0);
    };
    let Some(contact_id) = order_contact(db, tenant_id, contact_id, &email).await? else {
        return Ok(0);
    };

    // The journey's OWN re-book slot when it has one (the eight-slot shape), otherwise the separate
    // campaign this account has always used. One re-book email either way — never the ladder again.
    let mut enrolled = 0usize;
    match journey_with_arm(db, tenant_id, contact_id, PHASE_POST_NOSHOW).await? {
        Some(campaign_id) => {
            if enrol_into_phase(
                db,
                tenant_id,
                contact_id,
                campaign_id,
                PHASE_POST_NOSHOW,
                None,
            )
            .await?
            {
                enrolled += 1;
            }
        }
        None => {
            let campaigns = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM email_campaigns
                  WHERE tenant_id = $1 AND status = 'active' AND enrol_on_no_show
                  ORDER BY created_at",
            )
            .bind(tenant_id)
            .fetch_all(db)
            .await?;
            for campaign_id in campaigns {
                if enrol_into_campaign(db, tenant_id, contact_id, campaign_id).await? {
                    enrolled += 1;
                }
            }
        }
    }
    if enrolled > 0 {
        tracing::info!(
            tenant = %tenant_id,
            order = %order_id,
            contact = %contact_id,
            enrolled,
            "a no-show started the re-book follow-up"
        );
    }
    Ok(enrolled)
}

/// Call-site shape for the confirmation hook: a booking must never be refused because a sequence
/// could not be started, but a failure is logged instead of looking like "nobody was due a chase".
pub async fn fire_booking_confirmed(db: &PgPool, order_id: Uuid) {
    // BOOKING AGAIN TAGS THE CONTACT "rebooked" (Duet decision 2026-12-29): once per contact, set
    // by CoreSwift itself so the no-show template's two-days-later check (and any flow) can read it.
    crate::canvas_host::mark_rebooked(db, order_id).await;
    // The canvas hears the booking too (Card 22, INSTALL.md step 5) — same order, one place.
    crate::canvas_host::fire_booking(db, order_id, flow_canvas::nodes::BookingEvent::Booked).await;
    match on_booking_confirmed(db, order_id).await {
        Ok((0, 0)) => {}
        Ok((stopped, enrolled)) => tracing::info!(
            order = %order_id,
            stopped,
            enrolled,
            "booking campaigns updated on confirmation"
        ),
        Err(e) => tracing::warn!(
            order = %order_id,
            error = %e,
            "a confirmed booking could not update its campaign enrolments"
        ),
    }
}

/// Call-site shape for the no-show hook.
pub async fn fire_booking_no_show(db: &PgPool, order_id: Uuid) {
    crate::canvas_host::fire_booking(db, order_id, flow_canvas::nodes::BookingEvent::NoShow).await;
    match on_booking_no_show(db, order_id).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(order = %order_id, enrolments = n, "booking no-show enrolment"),
        Err(e) => tracing::warn!(
            order = %order_id,
            error = %e,
            "a no-show could not enrol its contact into the re-book follow-up"
        ),
    }
}
