-- Migration 309: the HOTTEST temperature tag wins (hot > warm > cold) — enforced in the database.
--
-- David 2026-12-19 (kanban t_6eb0d9fc, parent t_1ba76eeb). Same rule as FunnelSwift
-- `enforce_temperature_exclusivity`: a contact (or any record) holds ONE temperature tag and the
-- hottest wins, so assigning "warm" to somebody already marked "hot" must NOT cool them. The
-- exclusive-category trigger from migration 223 keeps one tag per group, but it has no ordering:
-- a plain AFTER-INSERT delete of the sibling would drop the hotter tag when the cooler one arrived.
--
-- This trigger runs BEFORE INSERT, so it decides the ordering first:
--   * a cooler tag arriving on a record that already holds a hotter one is SKIPPED (return NULL —
--     the row is never written; a caller using ON CONFLICT sees 0 rows affected and fires nothing);
--   * a hotter tag arriving replaces every cooler temperature tag for the same record.
--   * the comparison is BY NAME (lower-case, trimmed), so it holds for legacy spellings and for a
--     tag that was created without the exclusive category.
--
-- Every writer inherits it: the contact writer (external_api), the console /assign route, the
-- automation actions, the booking capture, the scoring engine, purchase sync and the webhook doors.

CREATE OR REPLACE FUNCTION tag_assignments_keep_hottest_temperature()
RETURNS trigger AS $$
DECLARE
    v_new text;
    v_rank int;
    v_hotter text;
BEGIN
    SELECT lower(btrim(name)) INTO v_new FROM tags WHERE id = NEW.tag_id;
    IF v_new IS NULL OR v_new NOT IN ('hot', 'warm', 'cold') THEN
        RETURN NEW;
    END IF;
    v_rank := CASE v_new WHEN 'hot' THEN 3 WHEN 'warm' THEN 2 ELSE 1 END;

    -- Does this record already hold a strictly hotter temperature tag?
    SELECT lower(btrim(t.name)) INTO v_hotter
      FROM tag_assignments ta
      JOIN tags t ON t.id = ta.tag_id
     WHERE ta.entity_type = NEW.entity_type
       AND ta.entity_id = NEW.entity_id
       AND ta.id <> NEW.id
       AND lower(btrim(t.name)) IN ('hot', 'warm', 'cold')
       AND CASE lower(btrim(t.name)) WHEN 'hot' THEN 3 WHEN 'warm' THEN 2 ELSE 1 END > v_rank
     LIMIT 1;

    IF v_hotter IS NOT NULL THEN
        -- A cooler tag never cools a hotter record: skip this assignment entirely.
        RETURN NULL;
    END IF;

    -- A hotter (or equal) tag replaces every cooler temperature tag for the same record.
    DELETE FROM tag_assignments ta
     USING tags t
     WHERE ta.tag_id = t.id
       AND ta.entity_type = NEW.entity_type
       AND ta.entity_id = NEW.entity_id
       AND ta.id <> NEW.id
       AND lower(btrim(t.name)) IN ('hot', 'warm', 'cold')
       AND CASE lower(btrim(t.name)) WHEN 'hot' THEN 3 WHEN 'warm' THEN 2 ELSE 1 END < v_rank;

    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS tag_assignments_hottest_temperature_trg ON tag_assignments;
CREATE TRIGGER tag_assignments_hottest_temperature_trg
    BEFORE INSERT ON tag_assignments
    FOR EACH ROW
    EXECUTE FUNCTION tag_assignments_keep_hottest_temperature();
