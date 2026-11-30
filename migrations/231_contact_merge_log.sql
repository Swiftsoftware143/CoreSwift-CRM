-- 231_contact_merge_log.sql — the record a duplicate MERGE leaves behind.
--
-- A merge folds one contact (the LOSER) into another (the SURVIVOR) of the SAME workspace: tags,
-- list memberships, custom field values, notes, timeline rows and every money/records row that
-- pointed at the loser are repointed to the survivor, and the loser is RETIRED (`is_active = false`)
-- rather than deleted. Nothing is removed from the customer's account, so nothing a report counted
-- yesterday silently disappears.
--
-- WHY THIS TABLE: the fleet rule is that a destructive-looking action must be fully recorded. A
-- merge is not reversible in one press (tags may have been folded away, a custom-field value may
-- have lost a conflict), so the merge log carries everything needed to audit — and, if needed, to
-- reconstruct by hand — what moved: the ids of the rows repointed, the field values that moved or
-- were kept on the survivor, and a FULL snapshot of the loser row as it stood before the merge.
--
-- The ids are deliberately plain `uuid` columns with NO foreign key: a merge record must outlive
-- both contacts. An `ON DELETE CASCADE` would erase the evidence the moment an operator deleted
-- the retired row, and `NO ACTION` would block that delete. `tenant_id` keeps the FK, so erasing a
-- whole workspace (the account-erasure door) still removes its merge records with it.

CREATE TABLE IF NOT EXISTS contact_merges (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    survivor_id     uuid NOT NULL,
    loser_id        uuid NOT NULL,
    -- The signed-in user who pressed Merge; NULL when the account behind it is later removed.
    merged_by       uuid REFERENCES users(id) ON DELETE SET NULL,
    merged_at       timestamp with time zone NOT NULL DEFAULT now(),
    -- The user-visible names as they were at merge time (the loser row is retired, so joining it
    -- later is not enough to name it in a report).
    survivor_name   text NOT NULL DEFAULT '',
    loser_name      text NOT NULL DEFAULT '',
    -- What moved: per-table row ids and counts, field values moved / kept, tags moved / skipped.
    moved           jsonb NOT NULL DEFAULT '{}'::jsonb,
    -- The loser row exactly as it was before it was retired, so a merge can be reconstructed.
    loser_snapshot  jsonb NOT NULL DEFAULT '{}'::jsonb
);

CREATE INDEX IF NOT EXISTS idx_contact_merges_tenant_at
    ON contact_merges (tenant_id, merged_at DESC);
CREATE INDEX IF NOT EXISTS idx_contact_merges_survivor
    ON contact_merges (survivor_id);
CREATE INDEX IF NOT EXISTS idx_contact_merges_loser
    ON contact_merges (loser_id);
