-- A TEMPERATURE TAG IS THE WORD, NOT THE ROW (David, 2026-11-26 via Muse seq 3047; kanban t_25d355fa).
--
-- 223_tag_category_exclusive.sql enforces "one tag per exclusive category" from the tag row's category_id.
-- That rule is right, and it was measured blind to a second row for the SAME WORD: every name-creating
-- writer (POST /api/tags without category_id, capture templates, campaigns, inbound capture, webhook
-- add-tag) inserts a tag with category_id NULL, and such a tag cannot belong to a group at all.
--
-- Measured live 2026-11-30 on the SwiftSoftware account: a contact holding `warm` (Lead Temperature,
-- is_exclusive) accepted a freshly created uncategorised `Hot` and kept BOTH. Re-assigning `hot` then
-- removed `warm` but left `Hot`, so the contradiction survived a swap.
--
-- Fix at the vocabulary door, so every writer inherits it without knowing the rule: a new tag with no
-- category takes the category of the existing tag with the same word in the same account
-- (case-insensitive). A tag that genuinely has no twin stays uncategorised, and an explicit category is
-- never overridden. With one category per word, 223's assignment trigger covers every writer.
--
-- Backfill first (a no-op on the live fleet: no account currently holds a word both with and without a
-- category — measured 2026-11-30), so pre-existing duplicate rows join their group too.

UPDATE tags t
   SET category_id = src.category_id
  FROM (
        SELECT DISTINCT ON (tenant_id, lower(name))
               tenant_id, lower(name) AS word, category_id
          FROM tags
         WHERE category_id IS NOT NULL
         ORDER BY tenant_id, lower(name), created_at
       ) src
 WHERE t.category_id IS NULL
   AND t.tenant_id = src.tenant_id
   AND lower(t.name) = src.word;

CREATE OR REPLACE FUNCTION tags_inherit_category_from_name()
RETURNS trigger AS $$
BEGIN
    IF NEW.category_id IS NULL THEN
        SELECT t.category_id
          INTO NEW.category_id
          FROM tags t
         WHERE t.tenant_id = NEW.tenant_id
           AND lower(t.name) = lower(NEW.name)
           AND t.category_id IS NOT NULL
           AND t.id <> NEW.id
         ORDER BY t.created_at
         LIMIT 1;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS tags_inherit_category_trg ON tags;
CREATE TRIGGER tags_inherit_category_trg
    BEFORE INSERT ON tags
    FOR EACH ROW
    EXECUTE FUNCTION tags_inherit_category_from_name();
