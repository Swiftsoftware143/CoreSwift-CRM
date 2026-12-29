-- CARD 10 (kanban t_8b1f5c98) — MONEY LEFT ON THE TABLE: ONE follow-up draft per person per group.
--
-- "Create follow-up" writes a plain agent_drafts row (agent `next_step`, channel `email`) into the
-- Approvals queue — nothing sends until a person presses Approve there. Pressing the button twice,
-- or a retried request, must be ONE draft, so this partial unique index names the draft by the
-- account and the `money_left_key` it carries in its meta ("<contact id>:<group>"). It covers only
-- a draft that is still OPEN: once the draft is approved, sent or declined, a later follow-up can
-- be made again.
--
-- Additive and reversible: DROP INDEX IF EXISTS uq_agent_drafts_money_left;
CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_drafts_money_left
    ON agent_drafts (tenant_id, (meta->>'money_left_key'))
    WHERE (meta->>'source') = 'money_left' AND status = 'draft';
