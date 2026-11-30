-- A TAG TRIGGER ENROLS: ONE ENROLMENT PER CONTACT PER CAMPAIGN (kanban t_e4e903cf, measured 2026-11-30).
--
-- `email_campaign_triggers` was configuration with no reader: the campaigns handlers wrote, listed and
-- deleted those rows and nothing else in the app ever looked at them, so assigning the tag enrolled
-- nobody (measured live: 0 triggers, 0 enrolments, 97 tag assignments, 19 campaigns). The fan-out now
-- lives in `campaigns::enrol::enrol_for_tag`, called from the ONE tag-assignment fan-out point every
-- caller-requested assignment already goes through (`automation::engine::fire_tag_trigger`), so all
-- twelve writers inherit it without a line changed in any of them.
--
-- This migration makes "one enrolment per contact per sequence" a DATABASE fact instead of a habit.
-- Without a unique constraint the writer's `ON CONFLICT DO NOTHING` has nothing to conflict on, so two
-- assignments landing at once (a cross-app tag sync and a console press) would insert two rows and the
-- runner would send step one twice.
--
-- Re-run-safe, and it deletes nothing: a deployment that already holds duplicate enrolment rows keeps
-- every one of them (a customer's mail history is not ours to drop) and the writer still refuses a
-- duplicate by checking for an existing row first.

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM email_campaign_enrollments
         GROUP BY campaign_id, entity_type, entity_id
        HAVING count(*) > 1
    ) THEN
        RAISE NOTICE 'email_campaign_enrollments already holds duplicate (campaign, entity) rows; the one-per-contact unique index was NOT created. The enrolment writer checks for an existing row before inserting.';
    ELSE
        CREATE UNIQUE INDEX IF NOT EXISTS email_campaign_enrollments_one_per_entity
            ON email_campaign_enrollments (campaign_id, entity_type, entity_id);
    END IF;
END
$$;

-- The trigger lookup is "which campaigns name this tag", so the index has to lead with tag_id; the
-- existing unique (campaign_id, tag_id) cannot serve it.
CREATE INDEX IF NOT EXISTS idx_email_campaign_triggers_tag
    ON email_campaign_triggers (tag_id);
