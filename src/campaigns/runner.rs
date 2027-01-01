//! The campaign runner — what actually SENDS a campaign step.
//!
//! Until this existed, campaigns were configuration with no engine: rows in `email_campaigns`, steps,
//! triggers and enrolments, and nothing anywhere that processed a due enrolment. Two consequences, and
//! the second is the reason this file matters: nothing ever sent a campaign, and the per-campaign
//! opt-out that the unsubscribe page records could never be acted on, because no code sent a campaign
//! message to act on.
//!
//! THE RULES, all of which are read from the same places the rest of the app reads them:
//!
//!  1. **A due enrolment sends its next step and advances.** `current_step` counts the steps already
//!     sent, so the step to send is `step_order = current_step + 1`. No such step means the campaign
//!     is finished, and that is what the row becomes.
//!  2. **A campaign opt-out is honoured before anything else.** If the address asked to stop THIS
//!     campaign, the enrolment becomes `unsubscribed`, the row is stamped, and no message is built at
//!     all. This is checked here rather than in the transport because it is a fact about the campaign,
//!     not about mail in general.
//!  3. **The account-wide gate still applies on top.** Class suppression, the daily/hourly allowance,
//!     the reputation watchdog, the footer and the one-click headers all live in `providers::deliver`,
//!     so a campaign cannot bypass a block the customer made on the unsubscribe page.
//!  4. **Campaigns leave on the account's OWN automation lane** (`mg.<domain>`), never the main domain
//!     that carries human replies, and never the platform identity. An account with no verified domain
//!     gets a recorded, permanent refusal instead of a silent fallback — the same rule the automation
//!     lane already enforces.
//!
//! Nothing here retries a failed send: an enrolment that failed stays put with the failure on the
//! outbound row, because re-sending a campaign step into a hard bounce is exactly how a domain dies.
//! A PERMANENT refusal (no sending identity for the account, or a destination that can never exist)
//! stops the enrolment on the spot with the refusal's own text in `stop_reason` — it does not walk the
//! remaining steps. Only a transient failure advances, which is why a campaign that could not send
//! can never report itself as `completed` with nothing delivered.

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::mail_compliance;

/// How many enrolments one tick will process. A cap keeps a backlog from pinning a worker thread and
/// keeps each tick's write set small; the next tick picks up where this one stopped.
const BATCH: i64 = 25;

struct DueEnrolment {
    enrolment_id: Uuid,
    campaign_id: Uuid,
    tenant_id: Uuid,
    campaign_name: String,
    entity_type: String,
    entity_id: Uuid,
    current_step: i32,
    /// The step just sent whose Flawless Follow-Up decision is due; `None` = fixed schedule.
    branch_from_step: Option<i32>,
    /// The campaign's review address, bound as `{{review_link}}` (kanban t_a43781bc).
    review_url: Option<String>,
    /// Which ARM of the journey this enrolment is working through (`ladder`, `post_booking`,
    /// `post_noshow`). The runner only ever walks steps of this phase, so the day-delay chase can
    /// finish without falling into the confirmation arm and a booking arm can start on its own.
    phase: String,
    /// The booked slot, when a step's delay is counted from it (`delay_anchor = 'booking_start'`).
    anchor_at: Option<DateTime<Utc>>,
    /// The campaign's own From identity (kanban t_198daf74). NULL = the workspace identity; the values
    /// are SNAPSHOTTED onto the outbound row, which is what the mailer reads.
    campaign_from_address: Option<String>,
    campaign_from_name: Option<String>,
}

/// What one tick did — returned so the caller can log a real number rather than a guess.
pub struct TickReport {
    pub processed: usize,
    pub sent: usize,
    pub opted_out: usize,
    pub completed: usize,
    pub refused: usize,
    /// Enrolments stopped because a step was refused PERMANENTLY — they keep the refusal's own
    /// reason on the row, so a campaign that could not send never reports itself as completed.
    pub stopped: usize,
}

// Merge fields and the branded header are bound by `campaigns::render` — the ONE renderer the
// preview endpoint also calls (kanban t_a43781bc). A second copy here is what let the runner send
// unbranded mail the screen never showed.

/// Process every enrolment that is due now. Safe to call every minute, and safe to call twice: the
/// step is advanced in the same statement family as the send, and a second tick sees the new
/// `next_send_at`.
pub async fn run_due(db: &PgPool) -> TickReport {
    let mut report = TickReport {
        processed: 0,
        sent: 0,
        opted_out: 0,
        completed: 0,
        refused: 0,
        stopped: 0,
    };

    let due = sqlx::query_as::<_, (
        Uuid,
        Uuid,
        Uuid,
        String,
        String,
        Uuid,
        i32,
        Option<i32>,
        Option<String>,
        String,
        Option<DateTime<Utc>>,
        Option<String>,
        Option<String>,
    )>(
        "SELECT e.id, e.campaign_id, c.tenant_id, c.name, e.entity_type, e.entity_id, e.current_step,
                e.branch_from_step, c.review_url, e.phase, e.anchor_at,
                c.from_address, c.from_name
           FROM email_campaign_enrollments e
           JOIN email_campaigns c ON c.id = e.campaign_id
          WHERE e.status = 'active'
            AND c.status = 'active'
            AND coalesce(e.next_send_at, now()) <= now()
          ORDER BY coalesce(e.next_send_at, now())
          LIMIT $1",
    )
    .bind(BATCH)
    .fetch_all(db)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(
        |(
            enrolment_id,
            campaign_id,
            tenant_id,
            campaign_name,
            entity_type,
            entity_id,
            current_step,
            branch_from_step,
            review_url,
            phase,
            anchor_at,
            campaign_from_address,
            campaign_from_name,
        )| DueEnrolment {
            enrolment_id,
            campaign_id,
            tenant_id,
            campaign_name,
            entity_type,
            entity_id,
            current_step,
            branch_from_step,
            review_url,
            phase,
            anchor_at,
            campaign_from_address,
            campaign_from_name,
        },
    )
    .collect::<Vec<_>>();

    for d in due {
        report.processed += 1;

        // ── who is this? A campaign addresses a CONTACT, and only a contact. Anything else is left
        // alone rather than guessed at: an enrolment naming a company or a deal has no mailbox.
        if d.entity_type != "contact" {
            continue;
        }
        let contact = sqlx::query_as::<
            _,
            (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            ),
        >(
            "SELECT first_name, last_name, email, phone FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(d.entity_id)
        .bind(d.tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        let Some((first, last, email, phone)) = contact else {
            // The contact was deleted: nothing to send, and the enrolment should not sit forever.
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET status = 'completed', completed_at = now(), branch_from_step = NULL
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .execute(db)
            .await;
            report.completed += 1;
            continue;
        };
        // An SMS step addresses the phone; an email step addresses the mailbox. Both are checked at
        // the step, not here, so a contact that only has one of the two still gets the step that fits.
        let email = email.filter(|e| e.contains('@'));

        // ── RULE 2: did this address ask to stop THIS campaign? Nothing is built if so.
        if let Some(addr) = email.as_deref() {
            if mail_compliance::campaign_opted_out(db, d.tenant_id, addr, d.campaign_id).await {
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments
                    SET status = 'unsubscribed', completed_at = now(), branch_from_step = NULL
                  WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .execute(db)
                .await;
                report.opted_out += 1;
                tracing::info!(
                    campaign = %d.campaign_name,
                    "campaign step skipped: the recipient opted out of this campaign"
                );
                continue;
            }
        }

        // ── FLAWLESS FOLLOW-UP: is this enrolment waiting on what the person DID?
        //
        // The decision is made (and recorded) HERE, by the same runner that sends, so there is no
        // second engine to keep honest. A branch that points at an earlier step cannot exist (the
        // writer refuses one), so a decision always moves the sequence forward or ends it.
        let mut current_step = d.current_step;
        if let Some(decision_step) = d.branch_from_step {
            match super::branch::decide(
                db,
                d.tenant_id,
                d.campaign_id,
                d.enrolment_id,
                d.entity_id,
                decision_step,
            )
            .await
            {
                Ok(super::branch::Decision::Next(next)) => {
                    current_step = next - 1;
                    let _ = sqlx::query(
                        "UPDATE email_campaign_enrollments SET branch_from_step = NULL WHERE id = $1",
                    )
                    .bind(d.enrolment_id)
                    .execute(db)
                    .await;
                }
                Ok(super::branch::Decision::Complete(reason)) => {
                    let _ = sqlx::query(
                        "UPDATE email_campaign_enrollments
                            SET status = 'completed', completed_at = now(), branch_from_step = NULL,
                                stop_reason = $2
                          WHERE id = $1",
                    )
                    .bind(d.enrolment_id)
                    .bind(&reason)
                    .execute(db)
                    .await;
                    report.completed += 1;
                    continue;
                }
                Err(e) => {
                    // Leave the enrolment where it is: a database that cannot answer must not be
                    // read as "no engagement" and push somebody down the silence branch.
                    tracing::warn!(
                        campaign = %d.campaign_name,
                        enrolment = %d.enrolment_id,
                        error = %e,
                        "follow-up decision could not be read; the enrolment waits for the next tick"
                    );
                    continue;
                }
            }
        }

        // ── which step is due? The NEXT one in THIS ARM, never "whatever has number current+1":
        // a journey's steps are numbered across all three arms, so the ladder ends at its last step
        // instead of walking into the confirmation arm's slot 6.
        let step = sqlx::query_as::<
            _,
            (
                Uuid,
                i32,
                Option<String>,
                Option<String>,
                Option<i32>,
                Option<i32>,
                String,
                Option<String>,
            ),
        >(
            "SELECT id, step_order, subject, body, delay_days, branch_wait_hours, channel, condition_key
               FROM email_campaign_steps
              WHERE campaign_id = $1 AND phase = $2 AND step_order > $3
              ORDER BY step_order
              LIMIT 1",
        )
        .bind(d.campaign_id)
        .bind(&d.phase)
        .bind(current_step)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();

        let Some((
            step_id,
            step_order,
            subject,
            body,
            delay_days,
            branch_wait_hours,
            step_channel,
            condition_key,
        )) = step
        else {
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET status = 'completed', completed_at = now(), branch_from_step = NULL
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .execute(db)
            .await;
            report.completed += 1;
            continue;
        };

        // ── A CONDITIONAL STEP LEAVES ONLY WHILE ITS CONDITION IS PROVEN (coreswift-playbooks v1).
        // A condition this engine cannot prove true from rows is HELD: the enrolment waits and is
        // re-checked on the next tick. Nothing is sent on an unproven condition.
        if let Some(cond) = condition_key.as_deref() {
            let met = d.entity_type == "contact"
                && crate::playbook_library::conditions::holds(db, d.tenant_id, d.entity_id, cond)
                    .await;
            if !met {
                tracing::debug!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    step = step_order,
                    condition = cond,
                    "conditional step held — the condition is not proven true"
                );
                continue;
            }
        }

        // ── A STEP WITH NO COPY SENDS NOTHING. A campaign is built as a skeleton so a writer can fill
        // it slot by slot; while a slot is blank the sequence STOPS here with the reason on the row
        // rather than mailing an empty message. This is the belt behind the campaign's own pause: the
        // brief is explicit that an empty body is worse than a campaign that never started.
        if body.as_deref().unwrap_or("").trim().is_empty() {
            let reason = format!(
                "step {} has no copy yet — the campaign sends nothing until the writer fills it",
                step_order
            );
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET status = 'stopped', stop_reason = $2, completed_at = now(),
                        branch_from_step = NULL
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .bind(&reason)
            .execute(db)
            .await;
            report.stopped += 1;
            tracing::warn!(
                campaign = %d.campaign_name,
                enrolment = %d.enrolment_id,
                step = step_order,
                "campaign step has no copy — the enrolment is stopped instead of sending an empty mail"
            );
            continue;
        }

        // ── INCENTIVESWIFT CAMPAIGNS PICKED INTO THIS STEP (kanban t_e85434ec) ───────────────────
        // The step body names the campaign link; the current name + URL resolve HERE. A campaign
        // that has ended (paused / drafted / past its end date / gone) never sends: the step is
        // flagged with the reason, THIS message is paused, the campaign is paused so no other
        // enrolment mails a dead link, and the workspace is told.
        // ── THE PLAYBOOK LIBRARY GUARD (kanban t_0a9c4d69, Card 18) ─────────────────────────────
        // What the library protects is enforced on the REAL send path, not only on the install:
        //  * Pause — wiring/bank instructions or private health/case details in the copy: the step
        //    is flagged (`guard_issue`), the enrolment and the campaign are paused. Nothing of
        //    this message leaves.
        //  * Wait — a review request while the customer has an open problem, or a general sales
        //    follow-up while an industry playbook is already following up: the step is left due and
        //    re-checked on the next pass (held, never dropped).
        match crate::playbook_library::guard::outbound_check(
            db,
            d.tenant_id,
            d.campaign_id,
            d.entity_id,
            subject.as_deref().unwrap_or(""),
            body.as_deref().unwrap_or(""),
        )
        .await
        {
            Ok(crate::playbook_library::guard::Outbound::Allow) => {
                let _ = sqlx::query(
                    "UPDATE email_campaign_steps SET guard_issue = NULL \
                      WHERE id = $1 AND tenant_id = $2 AND guard_issue IS NOT NULL",
                )
                .bind(step_id)
                .bind(d.tenant_id)
                .execute(db)
                .await;
            }
            Ok(crate::playbook_library::guard::Outbound::Wait(reason)) => {
                tracing::info!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    reason,
                    "playbook library guard: the step is held for now"
                );
                continue;
            }
            Ok(crate::playbook_library::guard::Outbound::Pause(issue)) => {
                let _ = sqlx::query(
                    "UPDATE email_campaign_steps SET guard_issue = $2 WHERE id = $1 AND tenant_id = $3",
                )
                .bind(step_id)
                .bind(&issue)
                .bind(d.tenant_id)
                .execute(db)
                .await;
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments \
                        SET status = 'paused', stop_reason = $2, branch_from_step = NULL \
                      WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .bind(&issue)
                .execute(db)
                .await;
                let _ = sqlx::query(
                    "UPDATE email_campaigns SET status = 'paused', updated_at = now() \
                      WHERE id = $1 AND tenant_id = $2 AND status = 'active'",
                )
                .bind(d.campaign_id)
                .bind(d.tenant_id)
                .execute(db)
                .await;
                report.stopped += 1;
                tracing::warn!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    issue = %issue,
                    "playbook library guard refused a message — the step and its campaign are paused"
                );
                continue;
            }
            Err(e) => {
                tracing::warn!(
                    campaign = %d.campaign_name,
                    error = %e,
                    "playbook library guard could not be read; the step waits for the next tick"
                );
                continue;
            }
        }

        let raw_body = body.as_deref().unwrap_or("").to_string();
        let resolved_links =
            crate::incentiveswift::render::resolve_step_links(db, d.tenant_id, step_id, &raw_body)
                .await;
        if !resolved_links.issues.is_empty() {
            let flag: String = resolved_links
                .issues
                .iter()
                .map(|i| i.reason.clone())
                .collect::<Vec<_>>()
                .join(" ");
            let _ = sqlx::query(
                "UPDATE email_campaign_steps SET link_issue = $2 \
                  WHERE id = $1 AND tenant_id = $3",
            )
            .bind(step_id)
            .bind(&flag)
            .bind(d.tenant_id)
            .execute(db)
            .await;
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments \
                    SET status = 'paused', stop_reason = $2, branch_from_step = NULL \
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .bind(&flag)
            .execute(db)
            .await;
            let _ = sqlx::query(
                "UPDATE email_campaigns SET status = 'paused' \
                  WHERE id = $1 AND tenant_id = $2 AND status = 'active'",
            )
            .bind(d.campaign_id)
            .bind(d.tenant_id)
            .execute(db)
            .await;
            crate::notifications::fanout::campaign_link_ended(
                db,
                d.tenant_id,
                &d.campaign_name,
                step_order,
                d.campaign_id,
                &flag,
            )
            .await;
            report.stopped += 1;
            tracing::warn!(
                campaign = %d.campaign_name,
                enrolment = %d.enrolment_id,
                step = step_order,
                "an IncentiveSwift campaign in this step has ended — the message is paused, never sent"
            );
            continue;
        }
        // The step can send again (the operator fixed the campaign): clear a stale flag.
        let _ = sqlx::query(
            "UPDATE email_campaign_steps SET link_issue = NULL \
              WHERE id = $1 AND tenant_id = $2 AND link_issue IS NOT NULL",
        )
        .bind(step_id)
        .bind(d.tenant_id)
        .execute(db)
        .await;

        let first = first.unwrap_or_default();
        let last = last.unwrap_or_default();
        let is_sms = step_channel == "sms";

        // ── WHO THIS STEP ADDRESSES. An email step needs a mailbox; an SMS step needs a number.
        // A contact missing the right one is STOPPED with a plain-English reason on the enrolment
        // rather than left due for ever (the old silent skip) or sent to the wrong field.
        //
        // Email goes through the ONE renderer (`campaigns::render::compose`, the same function the
        // screen's preview calls). A text goes through the same merge-token vocabulary but without
        // the branded header, the review link or the signature — those belong to mail, not to a
        // 160-character message.
        let (to_address, subject_text, mut body_text, body_html) = if is_sms {
            let Some(number) = phone
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
            else {
                let reason = "this contact has no phone number, so the text step cannot be sent";
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments
                        SET status = 'stopped', stop_reason = $2, completed_at = now(),
                            branch_from_step = NULL
                      WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .bind(reason)
                .execute(db)
                .await;
                report.stopped += 1;
                tracing::warn!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    step = step_order,
                    "campaign text step has no number to send to — the enrolment is stopped"
                );
                continue;
            };
            let contact_vars =
                crate::merge_tokens::ContactVars::load(db, d.tenant_id, d.entity_id).await;
            let vars = crate::merge_tokens::build_vars(
                db,
                d.tenant_id,
                contact_vars.as_ref(),
                &serde_json::json!({}),
            )
            .await;
            let sms_body = if resolved_links.links.is_empty() {
                body.as_deref().unwrap_or("").to_string()
            } else {
                crate::incentiveswift::render::apply_text(&raw_body, &resolved_links.links, true)
            };
            let mut text = crate::merge_tokens::render(&sms_body, &vars.to_value()).0;
            // THE SMS LEGAL LINE SURFACE at send time (also enforced in `deliver`).
            if let Ok(doc) =
                crate::legal_library::resolve_surface(db, d.tenant_id, "sms_legal_line", None, true)
                    .await
            {
                let line = doc.body.trim();
                if !line.is_empty() && !text.contains(line) {
                    if !text.trim().is_empty() {
                        text.push_str("\n\n");
                    }
                    text.push_str(line);
                }
            }
            (number, None, text, None)
        } else {
            let Some(addr) = email.as_deref() else {
                let reason = "this contact has no email address, so the email step cannot be sent";
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments
                        SET status = 'stopped', stop_reason = $2, completed_at = now(),
                            branch_from_step = NULL
                      WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .bind(reason)
                .execute(db)
                .await;
                report.stopped += 1;
                tracing::warn!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    step = step_order,
                    "campaign email step has no mailbox to send to — the enrolment is stopped"
                );
                continue;
            };
            // ── ONE RENDERER (kanban t_a43781bc) ────────────────────────────────────────────
            // The workspace's own header, the review link and the merge fields are bound by
            // `campaigns::render::compose`, the same function the campaign screen's preview calls, so
            // what an operator previews is what the person receives.
            let brand = super::render::branding_for(db, d.tenant_id).await;
            let demo = super::render::demo_link(db, d.tenant_id).await;
            let (resolved_text, resolved_html) = if resolved_links.links.is_empty() {
                let t = raw_body.clone();
                let h = super::render::to_html(&t);
                (t, h)
            } else {
                (
                    crate::incentiveswift::render::apply_text(
                        &raw_body,
                        &resolved_links.links,
                        false,
                    ),
                    crate::incentiveswift::render::apply_html(&raw_body, &resolved_links.links),
                )
            };
            let (subject_text, body_text, body_html) = super::render::compose_parts(
                subject.as_deref().unwrap_or(&d.campaign_name),
                &resolved_text,
                &resolved_html,
                &d.campaign_name,
                &first,
                &last,
                addr,
                d.review_url.as_deref(),
                demo.as_deref(),
                &brand,
            );
            // The sequence's OWN signature (or the workspace default) and the dotted token catalogue,
            // appended at SEND time (kanban t_f88afff0) — never written into the stored step copy.
            let contact_vars =
                crate::merge_tokens::ContactVars::load(db, d.tenant_id, d.entity_id).await;
            // THE SUBJECT carries the same vocabulary as the body (kanban t_cf475ea4): a library
            // template says `{{contact.first_name}}`, and `finish_message` below merges the BODY.
            // Rendering the subject with the same catalogue is what stops a sent message arriving
            // with a raw token in its subject line — a known field falls back, an unknown one does
            // not survive.
            let subject_text = {
                let vars = crate::merge_tokens::build_vars(
                    db,
                    d.tenant_id,
                    contact_vars.as_ref(),
                    &serde_json::json!({}),
                )
                .await;
                crate::merge_tokens::render(&subject_text, &vars.to_value()).0
            };
            let (body_text, body_html) = super::render::finish_message(
                db,
                d.tenant_id,
                d.campaign_id,
                contact_vars.as_ref(),
                body_text,
                body_html,
            )
            .await;
            (
                addr.to_string(),
                Some(subject_text),
                body_text,
                Some(body_html),
            )
        };

        // ── THE MESSAGE CAP (kanban t_3381e438): a campaign counts per contact across channels, the
        // same 2-in-24-hours / 5-in-7-days cap and the same text sub-cap every counted automation
        // meets. Over the cap = the step WAITS: one held row per step (with the "Held by message
        // cap" note on the contact's timeline), the enrolment parked, and the release pass clears it
        // to send when there is room. After 7 days the release pass skips the step and moves on.
        let cap_channel = if is_sms { "sms" } else { "email" };
        if let Some(held) =
            crate::message_cap::service::campaign_hold_for(db, d.enrolment_id, step_order).await
        {
            if held.released_at.is_none() {
                crate::message_cap::service::park_held_enrolment(db, d.enrolment_id).await;
                continue;
            }
        }
        let cap_req = crate::message_cap::service::AdmitRequest {
            tenant_id: d.tenant_id,
            contact_id: d.entity_id,
            channel: cap_channel.to_string(),
            source: "campaign".to_string(),
            rule_id: None,
            campaign_id: Some(d.campaign_id),
            priority: "normal".to_string(),
            detail: serde_json::json!({
                "campaign_name": d.campaign_name,
                "campaign_id": d.campaign_id,
                "step_order": step_order,
                "channel": cap_channel,
            }),
        };
        match crate::message_cap::service::admit(db, &cap_req).await {
            Ok(crate::message_cap::service::Admit::Admitted(_)) => {
                crate::message_cap::service::mark_campaign_hold_sent(
                    db,
                    d.enrolment_id,
                    step_order,
                )
                .await;
            }
            Ok(crate::message_cap::service::Admit::Held { reason }) => {
                crate::message_cap::service::hold_campaign_step(
                    db,
                    d.tenant_id,
                    d.entity_id,
                    d.campaign_id,
                    &d.campaign_name,
                    d.enrolment_id,
                    step_order,
                    cap_channel,
                    &reason,
                )
                .await;
                continue;
            }
            Err(e) => {
                tracing::warn!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    error = %e,
                    "message cap: campaign step could not be counted — not sent this tick"
                );
                continue;
            }
        }

        // ── RULE 4: the account's own automation lane, or a recorded refusal.
        // THE CAMPAIGN'S OWN SENDER DECIDES THE BASE when it named one (kanban t_198daf74): the lane
        // is `mg.<the domain of its From address>`, exactly as it is `mg.<main domain>` when the
        // campaign names none. A campaign may send from any domain the workspace has verified, so the
        // ladder starts from the campaign; a domain it has NOT verified keeps the derived base and is
        // then REFUSED BY NAME in `load_automation_delivery_config` — never silently re-based onto the
        // workspace's main domain.
        let automation_domain = match d
            .campaign_from_address
            .as_deref()
            .and_then(crate::sender_identity::address_domain)
        {
            Some(base) => Some(
                crate::communications::providers::automation_domain_for(db, d.tenant_id, &base)
                    .await,
            ),
            None => {
                crate::communications::providers::account_automation_domain(db, d.tenant_id).await
            }
        };

        // THE SMS CONSENT GATE AT QUEUE TIME (kanban t_d9573c38): a campaign text is checked
        // against the local do-not-text list and the shared consent layer BEFORE the row is
        // queued, and again inside `providers::deliver` right before the provider is asked. A
        // refused number waits for the next tick; it is never queued.
        if is_sms {
            if let Some(reason) =
                crate::sms_compliance::gate(db, d.tenant_id, &to_address, "marketing").await
            {
                tracing::info!(
                    campaign = %d.campaign_name,
                    enrolment = %d.enrolment_id,
                    "campaign text not queued: {reason}"
                );
                continue;
            }
        }

        let msg_id = Uuid::new_v4();
        let _ = sqlx::query(
            "INSERT INTO outbound_messages
                (id, tenant_id, contact_id, channel, to_address, subject, body, status,
                 automation_domain, template_data, from_address, from_name)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued', $8, $9, $10, $11)",
        )
        .bind(msg_id)
        .bind(d.tenant_id)
        .bind(d.entity_id)
        .bind(if is_sms { "sms" } else { "email" })
        .bind(&to_address)
        .bind(subject_text.as_deref())
        .bind(&body_text)
        // An SMS row carries no email automation domain: it did not go through the mail lane.
        .bind(if is_sms {
            None
        } else {
            automation_domain.as_deref()
        })
        .bind(serde_json::json!({
            "campaign_id": d.campaign_id,
            "campaign_name": d.campaign_name,
            "step_order": step_order,
            "channel": if is_sms { "sms" } else { "email" },
        }) as Value)
        // THE CAMPAIGN'S OWN SENDER, SNAPSHOTTED (kanban t_198daf74). The mailer reads these two
        // columns, so editing the campaign after the row was queued cannot rewrite a message already
        // in flight. NULL = the workspace identity, exactly as before.
        .bind(if is_sms {
            None
        } else {
            d.campaign_from_address.as_deref()
        })
        .bind(if is_sms {
            None
        } else {
            d.campaign_from_name.as_deref()
        })
        .execute(db)
        .await;

        // ── A TEXT CANNOT HIDE A URL: send the campaign NAME followed by its SHORT TRACKED LINK
        // (kanban t_e85434ec). The outbound row now exists, so the per-contact signed token can be
        // minted and stamped onto the queued message BEFORE it is handed to the SMS provider.
        if is_sms && !resolved_links.links.is_empty() {
            if let Ok(secret) = std::env::var("JWT_SECRET") {
                let mut text = body_text.clone();
                let mut changed = false;
                for l in &resolved_links.links {
                    if let Some(short) = crate::tracked_links::rewrite::mint_for_recipient(
                        db,
                        &secret,
                        d.tenant_id,
                        d.entity_id,
                        msg_id,
                        &l.url,
                    )
                    .await
                    {
                        text = text.replace(&l.url, &short);
                        changed = true;
                    }
                }
                if changed {
                    if sqlx::query("UPDATE outbound_messages SET body = $2 WHERE id = $1")
                        .bind(msg_id)
                        .bind(&text)
                        .execute(db)
                        .await
                        .is_ok()
                    {
                        body_text = text;
                    }
                }
            }
        }

        let outcome = if is_sms {
            // THE EXISTING SMS PATH: `deliver` dispatches on the config's channel, and the sms arm
            // already refuses a fiction number and a missing Telnyx credential with its own
            // plain-English reasons. No mail lane, no html part, no automation domain.
            let cfg = crate::communications::providers::load_delivery_config(
                db,
                msg_id,
                d.tenant_id,
                "sms",
                &to_address,
                None,
                &body_text,
            )
            .await;
            crate::communications::providers::deliver(db, &cfg, mail_compliance::CLASS_BULK).await
        } else {
            match automation_domain.as_deref() {
                Some(dom) => {
                    let mut cfg =
                        crate::communications::providers::load_automation_delivery_config(
                            db,
                            msg_id,
                            d.tenant_id,
                            dom,
                            &to_address,
                            subject_text.clone(),
                            &body_text,
                        )
                        .await;
                    // ── THE HTML PART (kanban t_a43781bc) ───────────────────────────────────────
                    // `body` stays the plain text the transport has always sent; the branded markup
                    // rides beside it as a real second part, the shape the operator support alert
                    // already uses. `deliver` appends the opt-out line to BOTH parts.
                    cfg.html = body_html;
                    crate::communications::providers::deliver(db, &cfg, mail_compliance::CLASS_BULK)
                        .await
                }
                None => crate::communications::providers::DeliveryOutcome::permanent(
                    "this account has no verified sending domain, so its automation lane \
                     (mg.<domain>) has no identity to send a campaign from",
                ),
            }
        };
        let _ = crate::communications::providers::record_attempt(db, msg_id, &outcome).await;
        if outcome.ok {
            report.sent += 1;
        } else if outcome.permanent {
            // ── A PERMANENT refusal can never succeed on a retry, and this is what used to make a
            // campaign LIE. Measured 2026-11-30: an enrolment on an account with no verified sending
            // domain walked every remaining step, one permanent refusal per step, and the campaign
            // ended `completed` with nothing delivered — the operator saw a finished sequence that
            // never sent a message. A permanent refusal (no sending identity, or a destination that
            // cannot exist) therefore STOPS this enrolment where it stands, with the reason on the
            // row, so the console can show it instead of inventing a success.
            let reason = outcome
                .error
                .clone()
                .unwrap_or_else(|| "the campaign step could not be delivered".into());
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET status = 'stopped', stop_reason = $2, completed_at = now(),
                        branch_from_step = NULL
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .bind(&reason)
            .execute(db)
            .await;
            report.stopped += 1;
            tracing::warn!(
                campaign = %d.campaign_name,
                msg = %msg_id,
                enrolment = %d.enrolment_id,
                error = %reason,
                "campaign step refused permanently — the enrolment is stopped, not advanced"
            );
            continue;
        } else {
            report.refused += 1;
            tracing::warn!(
                campaign = %d.campaign_name,
                msg = %msg_id,
                error = outcome.error.as_deref().unwrap_or("no reason given"),
                "campaign step did not send"
            );
        }

        // ── ADVANCE — or WAIT AND BRANCH.
        //
        // ONLY a transient failure reaches this point: a PERMANENT refusal has already stopped the
        // enrolment above with its reason, because walking the rest of a sequence that can never send
        // is what made a dead campaign read as a completed one. A transient step still advances, for
        // the reason it always did: retrying a campaign into one address is how a domain loses its
        // reputation, and the failure is already recorded on the outbound row.
        //
        // A step with a wait window AND at least one branch rule is a DECISION POINT: the next step is
        // chosen by what the person did, so nothing is scheduled yet. The enrolment is parked at this
        // step with `branch_from_step` set, and the decision becomes due when the window closes.
        let wait_hours = branch_wait_hours.unwrap_or(0);
        let branch_rules: i64 = if wait_hours > 0 {
            sqlx::query_scalar(
                "SELECT count(*) FROM email_campaign_step_branches
                  WHERE campaign_id = $1 AND step_order = $2",
            )
            .bind(d.campaign_id)
            .bind(step_order)
            .fetch_one(db)
            .await
            .unwrap_or(0)
        } else {
            0
        };
        if wait_hours > 0 && branch_rules > 0 {
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET current_step = $2, branch_from_step = $2, next_send_at = $3
                  WHERE id = $1",
            )
            .bind(d.enrolment_id)
            .bind(step_order)
            .bind(Utc::now() + super::branch::wait_window(wait_hours))
            .execute(db)
            .await;
            continue;
        }

        // The NEXT step of this arm: its delay, and what that delay is counted from. A step anchored
        // to `booking_start` ("the day before your call") is scheduled against the booked slot, not
        // against the send that preceded it — and a moment already in the past is pulled to now, so a
        // demo booked for tomorrow still gets its note instead of nothing.
        let next_step = sqlx::query_as::<_, (i32, String)>(
            "SELECT delay_days, delay_anchor FROM email_campaign_steps
              WHERE campaign_id = $1 AND phase = $2 AND step_order > $3
              ORDER BY step_order
              LIMIT 1",
        )
        .bind(d.campaign_id)
        .bind(&d.phase)
        .bind(step_order)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();

        match next_step {
            Some((days, anchor)) => {
                let base = if anchor == "booking_start" {
                    d.anchor_at.unwrap_or_else(Utc::now)
                } else {
                    Utc::now()
                };
                let gap = if anchor == "booking_start" {
                    days
                } else {
                    days.max(0)
                };
                let mut when = base + Duration::days(gap as i64);
                if when < Utc::now() + Duration::minutes(1) {
                    when = Utc::now() + Duration::minutes(1);
                }
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments
                        SET current_step = $2, next_send_at = $3
                      WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .bind(step_order)
                .bind(when)
                .execute(db)
                .await;
            }
            None => {
                let _ = sqlx::query(
                    "UPDATE email_campaign_enrollments
                        SET current_step = $2, status = 'completed', completed_at = now()
                      WHERE id = $1",
                )
                .bind(d.enrolment_id)
                .bind(step_order)
                .execute(db)
                .await;
                report.completed += 1;
            }
        }
        let _ = delay_days; // the CURRENT step's delay is history; the next step's delay schedules it
    }

    report
}
