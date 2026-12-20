-- 310 — RETIRE THE "COLD" LEAD-TEMPERATURE TAG (David, 2026-12-20)
--
-- David's correction: "No cold tag is not even necessary since the software for warm and hot
-- leads and if it's not tagged for hot then it's automatically warm."
--
-- Migration 308 (2026-12-19) seeded a third default tag, `cold`, into every account. It is not
-- needed: Warm is the default state and `hot` is the one temperature tag a person carries.
-- So this migration:
--
--   1. drops the seeded `cold` rows (those the 308 backfill created inside the exclusive
--      "Lead Temperature" / "Temperature" group, and any assignment to them) — the 11 rows
--      measured live on 2026-12-20 were all created by 308 and carried no assignments;
--   2. re-issues `tag_assignments_keep_hottest_temperature()` for the two-word vocabulary
--      (`hot` > `warm`), so the database trigger no longer knows the word `cold` at all.
--
-- Idempotent: a replay deletes nothing and rewrites the same function body.
-- A tenant-made tag called "cold" outside the temperature group is untouched — this retires
-- the default, not the word.
--
-- expand-of: the DELETE below removes ONLY the default `cold` tag row that migration 308 seeded
-- into the exclusive Lead Temperature group the day before (measured live 2026-12-20: 11 rows,
-- all created at 308's run timestamp, none with a single tag_assignment, none referenced by an
-- automation rule or campaign trigger). This reverses the 308 default per David's correction and
-- touches no customer-authored tag outside that group.

DELETE FROM tag_assignments ta
 USING tags t, tag_categories c
 WHERE ta.tag_id = t.id
   AND t.category_id = c.id
   AND lower(btrim(t.name)) = 'cold'
   AND lower(btrim(c.name)) IN ('lead temperature', 'temperature');

DELETE FROM tags t
 USING tag_categories c
 WHERE t.category_id = c.id
   AND lower(btrim(t.name)) = 'cold'
   AND lower(btrim(c.name)) IN ('lead temperature', 'temperature');

CREATE OR REPLACE FUNCTION tag_assignments_keep_hottest_temperature()
RETURNS trigger AS $$
DECLARE
    v_new text;
    v_rank int;
    v_hotter text;
BEGIN
    SELECT lower(btrim(name)) INTO v_new FROM tags WHERE id = NEW.tag_id;
    IF v_new IS NULL OR v_new NOT IN ('hot', 'warm') THEN
        RETURN NEW;
    END IF;
    v_rank := CASE v_new WHEN 'hot' THEN 2 ELSE 1 END;

    -- Does this record already hold the hotter temperature tag?
    SELECT lower(btrim(t.name)) INTO v_hotter
      FROM tag_assignments ta
      JOIN tags t ON t.id = ta.tag_id
     WHERE ta.entity_type = NEW.entity_type
       AND ta.entity_id = NEW.entity_id
       AND ta.id <> NEW.id
       AND lower(btrim(t.name)) IN ('hot', 'warm')
       AND CASE lower(btrim(t.name)) WHEN 'hot' THEN 2 ELSE 1 END > v_rank
     LIMIT 1;

    IF v_hotter IS NOT NULL THEN
        -- A cooler tag never cools a hotter record: skip this assignment entirely.
        RETURN NULL;
    END IF;

    -- A hotter (or equal) tag replaces the cooler temperature tag for the same record.
    DELETE FROM tag_assignments ta
     USING tags t
     WHERE ta.tag_id = t.id
       AND ta.entity_type = NEW.entity_type
       AND ta.entity_id = NEW.entity_id
       AND ta.id <> NEW.id
       AND lower(btrim(t.name)) IN ('hot', 'warm')
       AND CASE lower(btrim(t.name)) WHEN 'hot' THEN 2 ELSE 1 END < v_rank;

    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
