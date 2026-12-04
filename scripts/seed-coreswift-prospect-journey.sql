-- THE CORESWIFT PROSPECT JOURNEY — eight empty slots, wired, and PAUSED until the copy arrives
-- (David, 2026-12-04; kanban t_188484de).
--
-- WHAT THIS IS. One campaign holds the whole CoreSwift story as a table of contents: five reminder
-- slots on day 0 / 2 / 5 / 9 / 14, the confirmation and the day-before note once the prospect books,
-- and one re-book note if they do not turn up. Every slot is created with its internal title, its
-- one-line purpose and its arm (phase) — and an EMPTY subject and body, on purpose. David's writer
-- fills the copy later; a campaign that mails an empty body is worse than one that never started, so
-- the campaign is created `paused` and stays that way until somebody activates it in the console
-- (Campaigns -> the campaign -> Activate). The Activate switch is the ONLY thing that turns it on:
-- the runner selects enrolments with `c.status = 'active'`, and the tag trigger enrols nobody into a
-- paused campaign.
--
-- THE WIRING (already shipped, unchanged):
--   * trigger: the tag `CoreSwift Prospect`, through `email_campaign_triggers` (tag_assigned);
--   * stop_on_booking: a confirmed booking ends the ladder at once;
--   * slots 6-7 are the `post_booking` arm, entered on the confirmed booking, slot 7 counted from the
--     booked slot ("the day before" is the day before the call);
--   * slot 8 is the `post_noshow` arm, entered only when an operator records a no-show.
--
-- IDEMPOTENT. A slot is created only when the campaign does not already hold one at that step_order;
-- when it does, only the internal title / purpose / arm / delay are refreshed and a body that has
-- been written is NEVER touched. The one-time blanking of the old working copy happens only while the
-- campaign still has exactly the old five-step shape (no slot 6 yet), so a re-run after the writer
-- starts filling slots changes nothing.
--
-- Run: psql "$DATABASE_URL" -f scripts/seed-coreswift-prospect-journey.sql

DO $$
DECLARE
    v_tenant   uuid;
    v_campaign uuid;
    v_legacy   boolean;
    spec       record;
BEGIN
    SELECT id INTO v_tenant FROM tenants WHERE slug = 'swiftsoftware';
    IF v_tenant IS NULL THEN
        RAISE EXCEPTION 'the swiftsoftware workspace does not exist on this database';
    END IF;

    -- 1. The campaign row. Created paused; an existing row is kept and re-paused ONLY while every
    --    slot is still empty (once copy exists, the console switch is the source of truth).
    INSERT INTO email_campaigns
        (id, tenant_id, name, description, status, stop_on_booking, enrol_on_booking, enrol_on_no_show)
    SELECT gen_random_uuid(), v_tenant, 'CoreSwift — Prospect Onboarding',
           'The CoreSwift prospect journey in eight slots: five reminders while they have not booked '
           || '(day 0, 2, 5, 9, 14), the confirmation and day-before note once they book, and one '
           || 're-book note after a no-show. The copy is written in the console; the campaign sends '
           || 'nothing until it is switched on.',
           'paused', true, false, false
    WHERE NOT EXISTS (
        SELECT 1 FROM email_campaigns
         WHERE tenant_id = v_tenant AND name = 'CoreSwift — Prospect Onboarding'
    );

    SELECT id INTO v_campaign
      FROM email_campaigns
     WHERE tenant_id = v_tenant AND name = 'CoreSwift — Prospect Onboarding'
     ORDER BY created_at ASC
     LIMIT 1;

    -- 1b. THE ONE-TIME BLANKING. Only while the campaign still has the old five-step ladder and no
    --     booking slot: archive-in-place by emptying the working copy, which is kept outside the
    --     database in /opt/swift/audits/t_188484de/previous-copy.md.
    SELECT NOT EXISTS (
        SELECT 1 FROM email_campaign_steps WHERE campaign_id = v_campaign AND step_order > 5
    ) INTO v_legacy;

    IF v_legacy THEN
        UPDATE email_campaign_steps
           SET subject = NULL, body = ''
         WHERE campaign_id = v_campaign AND step_order BETWEEN 1 AND 5;
    END IF;

    -- 1c. Drop any slot beyond the eight (the old shape had five; a stray extra would be sent by the
    --     ladder after this reshuffle).
    DELETE FROM email_campaign_steps WHERE campaign_id = v_campaign AND step_order > 8;

    UPDATE email_campaigns c
       SET status = 'paused',
           stop_on_booking = true,
           enrol_on_booking = false,
           enrol_on_no_show = false,
           description = 'The CoreSwift prospect journey in eight slots: five reminders while they '
                      || 'have not booked (day 0, 2, 5, 9, 14), the confirmation and day-before note '
                      || 'once they book, and one re-book note after a no-show. The copy is written '
                      || 'in the console; the campaign sends nothing until it is switched on.',
           updated_at = now()
     WHERE c.id = v_campaign
       AND NOT EXISTS (
           SELECT 1 FROM email_campaign_steps s
            WHERE s.campaign_id = c.id AND btrim(s.body) <> ''
       );

    -- 2. The eight slots. Titles, order and arms are FIXED: the writer's brief keys off them.
    FOR spec IN
        SELECT * FROM (VALUES
            (1, '1 · Day 0 · Welcome + demo link', 'ladder', 0, 'previous',
             'Welcome: what CoreSwift does in one sentence, then the booking link {{demo_link}}.'),
            (2, '2 · Day 2 · Still interested?', 'ladder', 2, 'previous',
             'Nudge: are they still interested? Repeat {{demo_link}} and offer to work around their week.'),
            (3, '3 · Day 5 · What it does for you', 'ladder', 3, 'previous',
             'Value: three concrete things CoreSwift takes off their plate, then {{demo_link}}.'),
            (4, '4 · Day 9 · Proof', 'ladder', 4, 'previous',
             'Proof: one customer story or one number that makes the value believable.'),
            (5, '5 · Day 14 · Last call', 'ladder', 5, 'previous',
             'Last call: close the loop politely, say this is the final email, leave {{demo_link}}.'),
            (6, '6 · On booking · Confirmation', 'post_booking', 0, 'previous',
             'On booking: confirm the time, say what happens next, and how to move it.'),
            (7, '7 · Day before · What to expect', 'post_booking', -1, 'booking_start',
             'The day before the call: what to expect, who is on it, what to bring.'),
            (8, '8 · After the slot · No-show · re-book', 'post_noshow', 0, 'previous',
             'After the slot: if they did not attend, apologise once and offer one new time via '
             || '{{demo_link}}. The reminder ladder does not restart.')
        ) AS t(step_order, template_name, phase, delay_days, delay_anchor, purpose)
    LOOP
        IF NOT EXISTS (
            SELECT 1 FROM email_campaign_steps
             WHERE campaign_id = v_campaign AND step_order = spec.step_order
        ) THEN
            INSERT INTO email_campaign_steps
                (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose,
                 phase, delay_anchor)
            VALUES (gen_random_uuid(), v_campaign, spec.step_order, spec.template_name,
                    NULL, '', spec.delay_days, spec.purpose, spec.phase, spec.delay_anchor);
        ELSE
            UPDATE email_campaign_steps
               SET template_name = spec.template_name,
                   purpose = spec.purpose,
                   phase = spec.phase,
                   delay_days = spec.delay_days,
                   delay_anchor = spec.delay_anchor
             WHERE campaign_id = v_campaign AND step_order = spec.step_order;
        END IF;
    END LOOP;

    -- 3. The tag and the trigger that enrol a prospect. Never a second door: the trigger row is the
    --    one the tag fan-out reads.
    INSERT INTO tags (id, tenant_id, name, is_active)
    VALUES (gen_random_uuid(), v_tenant, 'CoreSwift Prospect', true)
    ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true;

    INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
    SELECT gen_random_uuid(), v_campaign, t.id, 'tag_assigned'
      FROM tags t
     WHERE t.tenant_id = v_tenant AND t.name = 'CoreSwift Prospect'
    ON CONFLICT (campaign_id, tag_id) DO NOTHING;
END $$;
