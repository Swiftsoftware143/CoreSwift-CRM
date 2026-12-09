-- 278 — the ONE table the boot tenancy gate named (kanban t_522c1af9).
--
-- The boot posture check on the deploy that shipped migrations/277 reported exactly one gap:
--   TENANCY GAP — booking_reminder_sends hold rows but carry no tenant_id …
-- It is the reminder-send ledger: one row per (booking, offset, audience) already sent, so a
-- restart or a second instance cannot repeat a reminder. Its parent is the booking, which carries
-- the tenant, so the same map/trigger treatment 277 applies to the other 32 children applies here.
--
-- expand-of: the SET NOT NULL below is on the `tenant_id` column this file ADDS and BACKFILLS from
-- the row's own booking in the same transaction; the table held zero rows at ship time, nothing is
-- deleted, and no customer value is rewritten.

INSERT INTO rls_tenant_child_map (child, fk_col, parent, parent_pk, note)
VALUES ('booking_reminder_sends', 'booking_id', 'booking_bookings', 'id', 'added by 278')
ON CONFLICT (child) DO UPDATE SET fk_col = EXCLUDED.fk_col, parent = EXCLUDED.parent;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                    WHERE table_schema = 'public' AND table_name = 'booking_reminder_sends'
                      AND column_name = 'tenant_id') THEN
        ALTER TABLE public.booking_reminder_sends ADD COLUMN IF NOT EXISTS tenant_id uuid;
    END IF;

    UPDATE public.booking_reminder_sends c
       SET tenant_id = p.tenant_id
      FROM public.booking_bookings p
     WHERE c.booking_id = p.id AND c.tenant_id IS NULL;

    IF NOT EXISTS (SELECT 1 FROM public.booking_reminder_sends WHERE tenant_id IS NULL) THEN
        ALTER TABLE public.booking_reminder_sends ALTER COLUMN tenant_id SET NOT NULL;
    END IF;

    DROP TRIGGER IF EXISTS rls_fill_tenant ON public.booking_reminder_sends;
    CREATE TRIGGER rls_fill_tenant BEFORE INSERT ON public.booking_reminder_sends
        FOR EACH ROW EXECUTE FUNCTION rls_fill_tenant_id();

    ALTER TABLE public.booking_reminder_sends ENABLE ROW LEVEL SECURITY;
    ALTER TABLE public.booking_reminder_sends FORCE ROW LEVEL SECURITY;
    DROP POLICY IF EXISTS tenant_isolation ON public.booking_reminder_sends;
    CREATE POLICY tenant_isolation ON public.booking_reminder_sends
        FOR ALL
        USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
               OR current_setting('app.service', true) = 'on')
        WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
               OR current_setting('app.service', true) = 'on');

    IF NOT EXISTS (SELECT 1 FROM pg_index i
                    WHERE i.indrelid = 'public.booking_reminder_sends'::regclass
                      AND EXISTS (SELECT 1 FROM pg_attribute a
                                   WHERE a.attrelid = i.indrelid AND a.attnum = i.indkey[0]
                                     AND a.attname = 'tenant_id')) THEN
        CREATE INDEX IF NOT EXISTS booking_reminder_sends_tenant_id_idx
            ON public.booking_reminder_sends (tenant_id);
    END IF;
END
$$;

-- Refuse to "succeed" with a gap anywhere, same assertion as 277.
DO $$
DECLARE
    n int;
    names text;
BEGIN
    SELECT count(*), string_agg(c.relname, ', ' ORDER BY c.relname)
      INTO n, names
      FROM pg_class c JOIN pg_namespace ns ON ns.oid = c.relnamespace
     WHERE ns.nspname = 'public' AND c.relkind = 'r'
       AND EXISTS (SELECT 1 FROM information_schema.columns ic
                    WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                      AND ic.column_name = 'tenant_id')
       AND NOT (c.relrowsecurity AND c.relforcerowsecurity);
    IF n > 0 THEN
        RAISE EXCEPTION 'rls: % tenant table(s) still without ENABLE+FORCE RLS: %', n, names;
    END IF;
END
$$;
