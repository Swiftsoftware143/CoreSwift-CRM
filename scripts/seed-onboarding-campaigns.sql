-- THE ONBOARDING CHAIN — per-product reminder campaigns, the demo chase, the confirmed sequence
-- and the no-show re-book arm (David, 2026-12-04; kanban t_7ddbd0c4).
--
-- WHAT THIS SEEDS (for the SwiftSoftware workspace only):
--   * one campaign per software product, enrolled by the tag `<Product> Prospect`;
--   * "Book a Demo" as its OWN campaign, enrolled by the `Demo Prospect` tag, so a prospect who
--     never picked a product is still chased;
--   * "Demo Booked — Confirmation", entered by the `booking_confirmed` event;
--   * "Demo No-Show — Re-book", entered only when an operator records a no-show.
--
-- The reminder ladder is the same everywhere: day 0 / 2 / 5 / 9 / 14 (five touches, then stop).
-- Every first message carries the public demo calendar link, `https://booking.coreswiftcrm.com/book/demo`.
--
-- Idempotent: a campaign is created only when the workspace does not already hold one with that
-- exact name, steps are created only when the campaign has none (a re-run never overwrites copy
-- David has since edited), and triggers are inserted ON CONFLICT DO NOTHING. Safe to run again.
--
-- Run: psql "$DATABASE_URL" -f scripts/seed-onboarding-campaigns.sql

DO $$
DECLARE
    v_tenant uuid;
    v_campaign uuid;
    spec record;
    step record;
BEGIN
    SELECT id INTO v_tenant FROM tenants WHERE slug = 'swiftsoftware';
    IF v_tenant IS NULL THEN
        RAISE EXCEPTION 'the swiftsoftware workspace does not exist on this database';
    END IF;

    FOR spec IN
        SELECT * FROM (VALUES
            -- name, product, tag, stop_on_booking, enrol_on_booking, enrol_on_no_show, blurb
            ('CoreSwift — Prospect Onboarding', 'CoreSwift', 'CoreSwift Prospect', true, false, false,
             'the CRM that keeps every lead, deal and follow-up in one place'),
            ('FunnelSwift — Prospect Onboarding', 'FunnelSwift', 'FunnelSwift Prospect', true, false, false,
             'landing pages and lead capture that turn visitors into named leads'),
            ('IncentiveSwift — Prospect Onboarding', 'IncentiveSwift', 'IncentiveSwift Prospect', true, false, false,
             'a loyalty and rewards programme your customers actually come back for'),
            ('WorkflowSwift — Prospect Onboarding', 'WorkflowSwift', 'WorkflowSwift Prospect', true, false, false,
             'automations that do the repetitive work while you get on with the business'),
            ('MissedCall — Prospect Onboarding', 'MissedCall', 'MissedCall Prospect', true, false, false,
             'an AI receptionist that answers the calls you miss and texts the caller back'),
            ('Book a Demo — Prospect Chase', 'SwiftSoftware', 'Demo Prospect', true, false, false,
             'a 20-minute walkthrough of the SwiftSoftware product you are interested in'),
            ('Demo Booked — Confirmation', 'SwiftSoftware', '', false, true, false,
             'your confirmed demo and what happens next'),
            ('Demo No-Show — Re-book', 'SwiftSoftware', '', false, false, true,
             'a new time for the demo you could not make')
        ) AS t(name, product, tag_name, stop_on_booking, enrol_on_booking, enrol_on_no_show, blurb)
    LOOP
        -- CoreSwift now lives in its OWN eight-slot journey (scripts/seed-coreswift-prospect-journey.sql,
        -- kanban t_188484de) and is paused until its copy is written. This script must not re-activate
        -- it or replace its slots: a re-run here would mail a skeleton.
        CONTINUE WHEN spec.name = 'CoreSwift — Prospect Onboarding';

        -- 1. The campaign row. Never a second campaign with the same name in this workspace.
        INSERT INTO email_campaigns
            (id, tenant_id, name, description, status,
             stop_on_booking, enrol_on_booking, enrol_on_no_show)
        SELECT gen_random_uuid(), v_tenant, spec.name,
               CASE
                   WHEN spec.enrol_on_booking THEN
                       'Entered the moment a demo booking is confirmed. Two emails: the confirmation and what to expect.'
                   WHEN spec.enrol_on_no_show THEN
                       'Entered only when an operator records a no-show. One email offering a new time — the reminder ladder is not restarted.'
                   ELSE
                       'Reminder ladder for ' || spec.product || ' prospects: day 0, 2, 5, 9, 14, then stop. The first message carries the demo booking link.'
               END,
               'active', spec.stop_on_booking, spec.enrol_on_booking, spec.enrol_on_no_show
        WHERE NOT EXISTS (
            SELECT 1 FROM email_campaigns
             WHERE tenant_id = v_tenant AND name = spec.name
        );

        -- Keep the flags true on a campaign that already exists (a re-run repairs a hand edit).
        UPDATE email_campaigns
           SET status = 'active',
               stop_on_booking = spec.stop_on_booking,
               enrol_on_booking = spec.enrol_on_booking,
               enrol_on_no_show = spec.enrol_on_no_show,
               updated_at = now()
         WHERE tenant_id = v_tenant AND name = spec.name;

        SELECT id INTO v_campaign
          FROM email_campaigns
         WHERE tenant_id = v_tenant AND name = spec.name
         ORDER BY created_at ASC
         LIMIT 1;

        -- 2. Steps — only when this campaign has none, so a re-run cannot overwrite written copy.
        IF NOT EXISTS (SELECT 1 FROM email_campaign_steps WHERE campaign_id = v_campaign) THEN
            IF spec.enrol_on_booking THEN
                FOR step IN
                    SELECT * FROM (VALUES
                        (1, 'C1 · Booked - confirmation',
                         'Confirmation: the time, what happens next, and how to move it.',
                         'You are booked — here is what happens next',
                         E'Hi {{first_name}},\n\nYour demo is confirmed. We will call you at the time you picked, and the whole thing takes about 20 minutes.\n\nIf you need a different time, reply to this email and we will move it — no problem at all.\n\n— SwiftSoftware',
                         0),
                        (2, 'C2 · Booked - what to expect',
                         'The day before: what to bring, who will be on the call, and how to join.',
                         'What to expect on your demo call',
                         E'Hi {{first_name}},\n\nA quick note before your demo.\n\nBring the one thing you most want to fix in your business right now. We will look at it together and show you exactly how the software handles it.\n\nThe call is a conversation, not a pitch. If it is not a fit, we will tell you.\n\n— SwiftSoftware',
                         1)
                    ) AS t(step_order, template_name, purpose, subject, body, delay_days)
                LOOP
                    INSERT INTO email_campaign_steps
                        (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose)
                    VALUES (gen_random_uuid(), v_campaign, step.step_order, step.template_name,
                            step.subject, step.body, step.delay_days, step.purpose);
                END LOOP;
            ELSIF spec.enrol_on_no_show THEN
                FOR step IN
                    SELECT * FROM (VALUES
                        (1, 'N1 · No-show - re-book',
                         'Apologise for missing them and offer one new time.',
                         'Sorry we missed you — shall we try another time?',
                         E'Hi {{first_name}},\n\nWe missed you at your demo, and that is on us for not confirming.\n\nIf you still want to talk it through, pick a new time here:\nhttps://booking.coreswiftcrm.com/book/demo\n\nIf the timing is wrong or you have changed your mind, just reply and tell us — we will not keep chasing.\n\n— SwiftSoftware',
                         0)
                    ) AS t(step_order, template_name, purpose, subject, body, delay_days)
                LOOP
                    INSERT INTO email_campaign_steps
                        (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose)
                    VALUES (gen_random_uuid(), v_campaign, step.step_order, step.template_name,
                            step.subject, step.body, step.delay_days, step.purpose);
                END LOOP;
            ELSE
                -- The five-touch ladder. Delays are GAPS: day 0, then +2, +3, +4, +5 = 0/2/5/9/14.
                FOR step IN
                    SELECT * FROM (VALUES
                        (1, '1 · Day 0 · Welcome + demo link',
                         'Welcome: one sentence on what it does, and the demo booking link.',
                         'A quick look at ' || spec.product || '?',
                         E'Hi {{first_name}},\n\nThanks for your interest in ' || spec.product || E' — ' || spec.blurb || E'.\n\nThe fastest way to see whether it fits is a 20-minute walkthrough. Pick a time that suits you here:\nhttps://booking.coreswiftcrm.com/book/demo\n\n— SwiftSoftware',
                         0),
                        (2, '2 · Day 2 · Still interested?',
                         'Short nudge: ask whether they still want to see it, and repeat the link.',
                         'Still thinking about ' || spec.product || '?',
                         E'Hi {{first_name}},\n\nNo pressure — just checking whether a quick look at ' || spec.product || E' is still useful to you.\n\nIf it is, grab a time here:\nhttps://booking.coreswiftcrm.com/book/demo\n\nIf the timing is wrong, reply with a better week and we will work around you.\n\n— SwiftSoftware',
                         2),
                        (3, '3 · Day 5 · What ' || spec.product || ' does for you',
                         'The value step: three concrete things it fixes, with the link again.',
                         'What ' || spec.product || ' actually does for you',
                         E'Hi {{first_name}},\n\nA few things ' || spec.product || E' takes off your plate:\n\n  • Every lead lands in one place, so nothing is lost in an inbox.\n  • Follow-up happens on time, even on the busy days.\n  • You can see what is working without building a spreadsheet.\n\nSee it on your own screen — pick a time here:\nhttps://booking.coreswiftcrm.com/book/demo\n\n— SwiftSoftware',
                         3),
                        (4, '4 · Day 9 · Last reminder',
                         'The second-to-last touch: one short reminder, no new argument.',
                         'One last reminder about your ' || spec.product || ' demo',
                         E'Hi {{first_name}},\n\nThis is the last reminder we will send about ' || spec.product || E'.\n\nIf you want to see it, the calendar is here:\nhttps://booking.coreswiftcrm.com/book/demo\n\nIf now is not the time, reply "not now" and we will leave you alone until you ask.\n\n— SwiftSoftware',
                         4),
                        (5, '5 · Day 14 · Last call',
                         'Final touch: close the loop politely, then stop. No further email follows.',
                         'Last call on ' || spec.product,
                         E'Hi {{first_name}},\n\nWe are closing your file on ' || spec.product || E', so this is the last email in this series.\n\nIf it comes back onto your list, the demo calendar is always here:\nhttps://booking.coreswiftcrm.com/book/demo\n\nThanks for your time, and good luck with the business.\n\n— SwiftSoftware',
                         5)
                    ) AS t(step_order, template_name, purpose, subject, body, delay_days)
                LOOP
                    INSERT INTO email_campaign_steps
                        (id, campaign_id, step_order, template_name, subject, body, delay_days, purpose)
                    VALUES (gen_random_uuid(), v_campaign, step.step_order, step.template_name,
                            step.subject, step.body, step.delay_days, step.purpose);
                END LOOP;
            END IF;
        END IF;

        -- 3. The TAG ADDED trigger. Never another door: a tag applied by FunnelSwift's sync,
        --    by a booking rule or by hand all fan out through the same engine.
        IF spec.tag_name <> '' THEN
            INSERT INTO tags (id, tenant_id, name, is_active)
            VALUES (gen_random_uuid(), v_tenant, spec.tag_name, true)
            ON CONFLICT (tenant_id, name) DO UPDATE SET is_active = true
            RETURNING id INTO v_campaign; -- reuse the variable for the tag id

            INSERT INTO email_campaign_triggers (id, campaign_id, tag_id, trigger_type)
            SELECT gen_random_uuid(), c.id, v_campaign, 'tag_assigned'
              FROM email_campaigns c
             WHERE c.tenant_id = v_tenant AND c.name = spec.name
            ON CONFLICT (campaign_id, tag_id) DO NOTHING;

            SELECT id INTO v_campaign
              FROM email_campaigns
             WHERE tenant_id = v_tenant AND name = spec.name
             ORDER BY created_at ASC
             LIMIT 1;
        END IF;
    END LOOP;
END $$;
