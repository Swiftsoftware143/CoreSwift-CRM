-- B226: the list member count is maintained by the TABLE, not by whichever writer remembered to refresh it.
--
-- `lists.member_count` was written by one place only (the list evaluator). Four other writers insert into
-- list_members -- automation actions, booking capture, booking notify, tag provisioning -- and none of them
-- touched the count, so the console number could disagree with real membership on any account where a
-- contact joined a list through automation, a booking or a tag rather than a re-evaluation. That is the
-- drift the Xride report saw as 91 -> 1 -> 0 with no edits: the membership rows were right, the stored
-- total was stale from a path that never recomputed it.
--
-- Measured at authoring time: 0 lists disagreed, so this is not a repair of existing drift; it makes the
-- invariant true by construction so no future writer can reintroduce it.
--
-- The count is recomputed for the affected list on every membership change, and once for every list now.

CREATE OR REPLACE FUNCTION refresh_list_member_count() RETURNS trigger AS $$
DECLARE
    target_list uuid;
BEGIN
    target_list := COALESCE(NEW.list_id, OLD.list_id);
    UPDATE lists
       SET member_count = (SELECT count(*) FROM list_members m WHERE m.list_id = target_list),
           updated_at   = now()
     WHERE id = target_list;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_list_members_count ON list_members;

CREATE TRIGGER trg_list_members_count
    AFTER INSERT OR DELETE ON list_members
    FOR EACH ROW EXECUTE FUNCTION refresh_list_member_count();

-- A membership moved between lists must fix BOTH lists, so UPDATE is handled separately.
CREATE OR REPLACE FUNCTION refresh_list_member_count_move() RETURNS trigger AS $$
BEGIN
    -- A membership that moves between lists must correct BOTH lists, or one drifts up and the other down.
    IF NEW.list_id IS DISTINCT FROM OLD.list_id THEN
        UPDATE lists
           SET member_count = (SELECT count(*) FROM list_members m WHERE m.list_id = OLD.list_id),
               updated_at   = now()
         WHERE id = OLD.list_id;
        UPDATE lists
           SET member_count = (SELECT count(*) FROM list_members m WHERE m.list_id = NEW.list_id),
               updated_at   = now()
         WHERE id = NEW.list_id;
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_list_members_count_move ON list_members;

CREATE TRIGGER trg_list_members_count_move
    AFTER UPDATE OF list_id ON list_members
    FOR EACH ROW EXECUTE FUNCTION refresh_list_member_count_move();

-- Backfill every list once so the stored column starts provably equal to real membership.
UPDATE lists l
   SET member_count = (SELECT count(*) FROM list_members m WHERE m.list_id = l.id),
       updated_at   = l.updated_at;
