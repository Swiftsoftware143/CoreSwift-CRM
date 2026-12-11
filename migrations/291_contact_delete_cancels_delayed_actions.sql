-- 291_contact_delete_cancels_delayed_actions.sql
--
-- Deleting a contact left its queued cadence steps behind, and they fired days later as ghost work.
--
-- The default cadence (David, 2026-12-04) queues a `delayed_actions` row per step, naming its target
-- polymorphically: entity_type='contact', entity_id=<contact id>. There is no foreign key to
-- `contacts` on that pair, so nothing retired those rows when the contact went. Measured live
-- 2026-12-11: creating a contact queued a "no reply in 3 days" step; deleting the contact answered
-- 200, the auto-created task cascaded away (tasks.contact_id is ON DELETE CASCADE) but the queued
-- step stayed `cancelled = false` — and that same workspace already held 23 such pending rows whose
-- contact no longer existed. When their wait elapses the worker creates a follow-up task for a
-- person who is gone (a task whose contact name renders empty, assigned to nobody).
--
-- Two parts, both idempotent:
--   1. the before-delete trigger every path runs, extended to cancel the contact's pending steps in
--      the same statement set that retires its tag assignments and list memberships;
--   2. a one-time backfill for the rows already orphaned before this fix. Cancelling (not deleting)
--      keeps the audit trail: the row still says a step was scheduled and that it was stood down.
--
-- Scoped by entity identity, never by a name pattern: a row is touched only when it targets a
-- contact id that no tenant's `contacts` row holds any more.

CREATE OR REPLACE FUNCTION public.contacts_delete_polymorphic_children()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
BEGIN
    DELETE FROM tag_assignments
     WHERE entity_type = 'contact' AND entity_id = OLD.id;
    DELETE FROM list_members
     WHERE contact_id = OLD.id;
    -- A queued cadence step names its contact polymorphically (no FK to cascade), so a deleted
    -- contact's nudge/win-back steps would otherwise fire for a person who no longer exists.
    UPDATE delayed_actions
       SET cancelled = true, updated_at = NOW()
     WHERE entity_type = 'contact' AND entity_id = OLD.id
       AND executed = false AND cancelled = false;
    RETURN OLD;
END;
$function$;

-- Backfill: pending steps whose target contact is already gone can never do anything useful.
UPDATE delayed_actions da
   SET cancelled = true, updated_at = NOW()
 WHERE da.entity_type = 'contact'
   AND da.executed = false
   AND da.cancelled = false
   AND NOT EXISTS (SELECT 1 FROM contacts c WHERE c.id = da.entity_id);
