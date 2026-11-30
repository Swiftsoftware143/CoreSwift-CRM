-- FLAWLESS FOLLOW-UP (David, 2026-11-30, David 2026-11-30).
--
-- The sequence engine could send steps on a fixed clock and nothing else: every enrolment walked
-- step 1 -> 2 -> 3 whatever the person did. Opens, clicks and replies were already RECORDED
-- (`email_events`, written by the provider webhook) but no code read them to decide anything.
--
-- This migration adds the shape the follow-up needs, and it is additive: every existing campaign keeps
-- its fixed schedule, because a step with no branch rule behaves exactly as it did before.
--
--   1. A step may become a DECISION POINT: `branch_wait_hours` says how long to wait after it is sent
--      before looking at what the person did.
--   2. `email_campaign_step_branches` says where each outcome goes. Conditions are the three things a
--      sequence can observe about one message — clicked a link, opened it, or neither — plus `replied`,
--      which is a STOP rule by design (a person answered; do not keep selling).
--   3. `email_campaign_branch_log` is the per-contact timeline and the idempotency guard: one row per
--      enrolment per decision step, so re-delivering the same event can never move a contact twice.
--   4. `email_campaign_engagement_triggers` turns an open / click / reply / silence into an ENROLMENT in
--      another campaign, so "when they open, start this" is a rule rather than a manual step.

ALTER TABLE email_campaign_steps
    ADD COLUMN IF NOT EXISTS branch_wait_hours integer;

-- `branch_from_step` = the step just sent whose branch decision is due. NULL means the enrolment is on
-- the ordinary sequential path, which is every enrolment that existed before this migration.
ALTER TABLE email_campaign_enrollments
    ADD COLUMN IF NOT EXISTS branch_from_step integer,
    ADD COLUMN IF NOT EXISTS stop_reason text;

-- A stopped enrolment is not a completed one: "we finished the sequence" and "a human replied, so we
-- stopped" are different facts and the per-rule counts report them separately.
ALTER TABLE email_campaign_enrollments
    DROP CONSTRAINT IF EXISTS email_campaign_enrollments_status_check;
ALTER TABLE email_campaign_enrollments
    ADD CONSTRAINT email_campaign_enrollments_status_check
    CHECK (status = ANY (ARRAY['active', 'paused', 'completed', 'unsubscribed', 'stopped']));

CREATE TABLE IF NOT EXISTS email_campaign_step_branches (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    campaign_id     uuid NOT NULL REFERENCES email_campaigns(id) ON DELETE CASCADE,
    step_order      integer NOT NULL,
    condition       text NOT NULL
        CHECK (condition IN ('clicked', 'opened', 'no_open', 'replied')),
    next_step_order integer,
    label           text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (campaign_id, step_order, condition)
);

CREATE INDEX IF NOT EXISTS idx_campaign_step_branches_campaign
    ON email_campaign_step_branches (campaign_id, step_order);

-- One row per contact per decision step, ever. This is the "never a loop" guarantee: the decision is
-- written with ON CONFLICT DO NOTHING, and a second delivery of the same event finds the row and stops.
CREATE TABLE IF NOT EXISTS email_campaign_branch_log (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    campaign_id     uuid NOT NULL REFERENCES email_campaigns(id) ON DELETE CASCADE,
    enrolment_id    uuid NOT NULL REFERENCES email_campaign_enrollments(id) ON DELETE CASCADE,
    contact_id      uuid,
    decision_step   integer NOT NULL,
    condition       text NOT NULL,
    next_step_order integer,
    reason          text,
    evidence        jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (enrolment_id, decision_step)
);

CREATE INDEX IF NOT EXISTS idx_campaign_branch_log_campaign
    ON email_campaign_branch_log (campaign_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_campaign_branch_log_contact
    ON email_campaign_branch_log (tenant_id, contact_id, created_at DESC);

CREATE TABLE IF NOT EXISTS email_campaign_engagement_triggers (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    campaign_id   uuid NOT NULL REFERENCES email_campaigns(id) ON DELETE CASCADE,
    trigger_type  text NOT NULL
        CHECK (trigger_type IN ('opened', 'clicked', 'replied', 'no_open_within')),
    link_contains text,
    wait_hours    integer,
    is_active     boolean NOT NULL DEFAULT true,
    created_at    timestamptz NOT NULL DEFAULT now()
);

-- One rule per campaign per shape: re-adding the same rule is a no-op rather than a second enrolment
-- path that can disagree with the first about the link or the wait.
CREATE UNIQUE INDEX IF NOT EXISTS uq_campaign_engagement_trigger
    ON email_campaign_engagement_triggers
       (campaign_id, trigger_type, coalesce(link_contains, ''), coalesce(wait_hours, 0));
