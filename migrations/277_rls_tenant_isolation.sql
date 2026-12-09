-- 277 — TENANT SEPARATION AT THE DATABASE (kanban t_522c1af9).
--
-- WHY
--   `WHERE tenant_id = $1` in every handler is one forgotten line away from a breach, so the
--   database itself is the backstop. Measured on this app 2026-12-09: the container connected as
--   `swift` — `rolsuper = t`, `rolbypassrls = t` — so a policy would have been INERT even if one
--   had existed. The ownership split ships with this file, not after it:
--
--     * the tables stay owned by the MIGRATION role (`swift`), which runs `sqlx::migrate!` and
--       nothing else;
--     * the app connects as `app_coreswiftcrm`: LOGIN, NOSUPERUSER, NOBYPASSRLS, NOCREATEDB,
--       NOCREATEROLE, owning NOTHING (`scripts/arch/provision-app-role.sh`).
--
-- HOW A QUERY IS SCOPED
--   `src/db.rs` writes two session variables on EVERY connection checkout
--   (`after_connect` AND `before_acquire` — sqlx hands a NEW connection to the caller without
--   running `before_acquire`, measured on XrideDispatch 2026-12-09):
--
--     app.tenant_id = '<uuid>'  — a customer request/job: only that tenant's rows exist
--     app.service   = 'on'      — declared system work (boot repairs, workers, public routes,
--                                 internal sibling-app routes, the platform-admin console)
--
--   Neither set (any query outside a declared scope) matches NOTHING: the policy fails CLOSED.
--   `nullif(current_setting('app.tenant_id', true), '')::uuid` is NULL when the GUC is unset or
--   empty, and `tenant_id = NULL` is NULL — not true — so the row is invisible. There is
--   deliberately no "unset means everything" arm.
--
-- FORCE, not just ENABLE
--   Without FORCE the table OWNER bypasses its own policy. FORCE makes the policy bind the owner
--   too; only a superuser (the migration role) is exempt, and that role serves no customer query.
--
-- THE CHILD TABLES
--   Every table that is per-tenant gets a `tenant_id`. Where a table only knows its parent
--   (`contact_field_values.contact_id`, `ticket_messages.ticket_id`, …) the column is BACKFILLED
--   from that parent and kept filled by a BEFORE INSERT trigger, so an existing INSERT that does
--   not name `tenant_id` keeps working — and a write for another tenant's parent is REFUSED by the
--   policy's WITH CHECK instead of being accepted.
--
-- expand-of: TENANT SEPARATION (kanban t_522c1af9). The SET NOT NULL statements are on the
-- `tenant_id` columns this file itself ADDS and BACKFILLS from the row's own parent in the same
-- transaction; every row resolves (the dry run reported zero unresolved rows), no existing column
-- changes type, and no row is deleted or rewritten except to fill a value it never had. Nothing a
-- customer keeps is removed. Verified with a rolled-back dry run on the live database and on a
-- from-zero install before this shipped.
--
-- IDEMPOTENT: re-running drops and recreates the same policy, re-asserts the flags, re-checks the
-- backfill and touches no customer value. The only tables it creates are instruments:
-- `rls_probes` (the cross-tenant test's write arm) and `rls_tenant_child_map` (the parent map the
-- trigger reads); neither holds customer data.

-- ── 1. instruments ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS rls_probes (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL,
    note text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE rls_probes IS
    'Probe table for the cross-tenant RLS acceptance (scripts/arch/cross-tenant-rls-test.sh). Carries NO customer data; every row is created and removed by that test.';

CREATE TABLE IF NOT EXISTS rls_tenant_child_map (
    child     text PRIMARY KEY,
    fk_col    text NOT NULL,
    parent    text NOT NULL,
    parent_pk text NOT NULL DEFAULT 'id',
    note      text NOT NULL DEFAULT ''
);

COMMENT ON TABLE rls_tenant_child_map IS
    'Child table -> parent that owns its tenant_id. Read by rls_fill_tenant_id() at INSERT time. Schema metadata only, no customer data.';

INSERT INTO rls_tenant_child_map (child, fk_col, parent, parent_pk, note) VALUES
    ('contact_field_values',          'contact_id',          'contacts',                  'id', ''),
    ('deal_field_values',             'opportunity_id',      'opportunities',             'id', ''),
    ('opportunity_stage_history',     'opportunity_id',      'opportunities',             'id', ''),
    ('ticket_messages',               'ticket_id',           'tickets',                   'id', ''),
    ('email_campaign_steps',          'campaign_id',         'email_campaigns',           'id', ''),
    ('email_campaign_triggers',       'campaign_id',         'email_campaigns',           'id', ''),
    ('email_campaign_enrollments',    'campaign_id',         'email_campaigns',           'id', ''),
    ('email_campaign_step_branches',  'campaign_id',         'email_campaigns',           'id', 'FK absent; column kept honest when present'),
    ('pipeline_stages',               'pipeline_id',         'pipelines',                 'id', ''),
    ('booking_resources',             'calendar_id',         'booking_calendars',         'id', ''),
    ('booking_availability_rules',    'resource_id',         'booking_resources',         'id', 'parent converted first'),
    ('booking_slots',                 'resource_id',         'booking_resources',         'id', 'parent converted first'),
    ('booking_bundles',               'calendar_id',         'booking_calendars',         'id', ''),
    ('calendar_slots',                'calendar_id',         'booking_calendars',         'id', ''),
    ('calendar_subdomains',           'calendar_id',         'booking_calendars',         'id', ''),
    ('checklist_progress',            'instance_id',         'checklist_instances',       'id', ''),
    ('checklist_stages',              'template_id',         'checklist_templates',       'id', ''),
    ('round_robin_members',           'team_id',             'round_robin_teams',         'id', ''),
    ('round_robin_assignments',       'team_id',             'round_robin_teams',         'id', ''),
    ('score_history',                 'contact_id',          'contacts',                  'id', ''),
    ('tag_mappings',                  'integration_id',      'integrations',              'id', ''),
    ('password_resets',               'user_id',             'users',                     'id', ''),
    ('email_changes',                 'user_id',             'users',                     'id', ''),
    ('user_avatars',                  'user_id',             'users',                     'id', ''),
    ('private_email_message_labels',  'message_id',          'private_email_messages',    'id', ''),
    ('private_email_auto_reply_sent', 'rule_id',             'private_email_auto_replies', 'id', ''),
    ('playbook_versions',             'playbook_id',         'playbooks',                 'id', ''),
    ('custom_fields',                 'object_id',           'custom_objects',            'id', ''),
    ('event_logs',                    'business_profile_id', 'business_profiles',         'id', 'FK nullable: tenant_id stays nullable'),
    ('followup_queue',                'business_profile_id', 'business_profiles',         'id', ''),
    ('automation_webhook_logs',       'webhook_id',          'automation_webhooks',       'id', 'FK nullable: tenant_id stays nullable'),
    ('portfolio_sync_outbox',         'portfolio_id',        'portfolio_companies',       'id', '')
ON CONFLICT (child) DO UPDATE
    SET fk_col = EXCLUDED.fk_col, parent = EXCLUDED.parent,
        parent_pk = EXCLUDED.parent_pk, note = EXCLUDED.note;

-- ── 2. the trigger that keeps a child's tenant_id true ────────────────────────────────────────

CREATE OR REPLACE FUNCTION rls_fill_tenant_id() RETURNS trigger
LANGUAGE plpgsql AS $fn$
DECLARE
    m rls_tenant_child_map;
    fk uuid;
BEGIN
    IF NEW.tenant_id IS NOT NULL THEN
        RETURN NEW;
    END IF;
    SELECT * INTO m FROM rls_tenant_child_map WHERE child = TG_TABLE_NAME;
    IF m.child IS NULL THEN
        RETURN NEW;
    END IF;
    EXECUTE format('SELECT ($1::jsonb ->> %L)::uuid', m.fk_col) INTO fk USING to_jsonb(NEW);
    IF fk IS NULL THEN
        RETURN NEW;
    END IF;
    EXECUTE format('SELECT tenant_id FROM public.%I WHERE %I = $1', m.parent, m.parent_pk)
        INTO NEW.tenant_id USING fk;
    RETURN NEW;
END
$fn$;

-- ── 3. add + backfill tenant_id on the child tables, then keep it filled ─────────────────────

DO $$
DECLARE
    m record;
    v_rows bigint;
    v_nulls bigint;
    v_changed bigint;
    v_pass int;
    v_total bigint;
BEGIN
    -- PASS 1 — the column exists on every child before anything is backfilled.
    FOR m IN SELECT * FROM rls_tenant_child_map ORDER BY child LOOP
        IF to_regclass(format('public.%I', m.child)) IS NULL THEN
            RAISE NOTICE 'rls: % does not exist here — map entry kept for a later install', m.child;
            CONTINUE;
        END IF;
        IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                        WHERE table_schema = 'public' AND table_name = m.child
                          AND column_name = 'tenant_id') THEN
            EXECUTE format('ALTER TABLE public.%I ADD COLUMN IF NOT EXISTS tenant_id uuid', m.child);
            RAISE NOTICE 'rls: % gained a tenant_id column', m.child;
        END IF;
    END LOOP;

    -- PASS 2 — backfill, repeated until nothing changes, so a child whose PARENT is itself a child
    -- (booking_slots -> booking_resources -> booking_calendars) resolves on the next round.
    FOR v_pass IN 1..5 LOOP
        v_total := 0;
        FOR m IN SELECT * FROM rls_tenant_child_map ORDER BY child LOOP
            IF to_regclass(format('public.%I', m.child)) IS NULL THEN
                CONTINUE;
            END IF;
            EXECUTE format(
                'UPDATE public.%I c SET tenant_id = p.tenant_id
                   FROM public.%I p WHERE c.%I = p.%I AND c.tenant_id IS NULL',
                m.child, m.parent, m.fk_col, m.parent_pk);
            GET DIAGNOSTICS v_changed = ROW_COUNT;
            v_total := v_total + v_changed;
        END LOOP;
        EXIT WHEN v_total = 0;
    END LOOP;

    -- PASS 3 — NOT NULL where every row resolved, and the trigger that keeps it true.
    FOR m IN SELECT * FROM rls_tenant_child_map ORDER BY child LOOP
        IF to_regclass(format('public.%I', m.child)) IS NULL THEN
            CONTINUE;
        END IF;
        EXECUTE format('SELECT count(*), count(*) FILTER (WHERE tenant_id IS NULL)
                          FROM public.%I', m.child) INTO v_rows, v_nulls;
        IF v_nulls = 0 THEN
            EXECUTE format('ALTER TABLE public.%I ALTER COLUMN tenant_id SET NOT NULL', m.child);
        ELSE
            RAISE NOTICE 'rls: % keeps tenant_id NULLABLE — % of % row(s) resolve to no tenant', m.child, v_nulls, v_rows;
        END IF;
        EXECUTE format('DROP TRIGGER IF EXISTS rls_fill_tenant ON public.%I', m.child);
        EXECUTE format(
            'CREATE TRIGGER rls_fill_tenant BEFORE INSERT ON public.%I
               FOR EACH ROW EXECUTE FUNCTION rls_fill_tenant_id()', m.child);
    END LOOP;
END
$$;

-- `account_erasures` names its tenant in `erased_tenant_id`: same rule, without a parent join.
DO $$
BEGIN
    IF to_regclass('public.account_erasures') IS NOT NULL THEN
        IF NOT EXISTS (SELECT 1 FROM information_schema.columns
                        WHERE table_schema = 'public' AND table_name = 'account_erasures'
                          AND column_name = 'tenant_id') THEN
            ALTER TABLE public.account_erasures ADD COLUMN IF NOT EXISTS tenant_id uuid;
        END IF;
        UPDATE public.account_erasures
           SET tenant_id = erased_tenant_id
         WHERE tenant_id IS NULL AND erased_tenant_id IS NOT NULL;
        IF NOT EXISTS (SELECT 1 FROM public.account_erasures WHERE tenant_id IS NULL) THEN
            ALTER TABLE public.account_erasures ALTER COLUMN tenant_id SET NOT NULL;
        END IF;
    END IF;
END
$$;

-- ── 4. ENABLE + FORCE ROW LEVEL SECURITY + one policy, on every tenant table ────────────────

DO $$
DECLARE
    t text;
    n int := 0;
BEGIN
    FOR t IN
        SELECT c.relname
          FROM pg_class c
          JOIN pg_namespace ns ON ns.oid = c.relnamespace
         WHERE ns.nspname = 'public'
           AND c.relkind = 'r'
           AND c.relname <> '_sqlx_migrations'
           AND EXISTS (SELECT 1 FROM information_schema.columns ic
                        WHERE ic.table_schema = 'public'
                          AND ic.table_name = c.relname
                          AND ic.column_name = 'tenant_id')
         ORDER BY c.relname
    LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('DROP POLICY IF EXISTS tenant_isolation ON public.%I', t);
        EXECUTE format(
            $fmt$CREATE POLICY tenant_isolation ON public.%I
                    FOR ALL
                    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                           OR current_setting('app.service', true) = 'on')
                    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                           OR current_setting('app.service', true) = 'on')$fmt$, t);
        n := n + 1;
    END LOOP;
    RAISE NOTICE 'rls: % table(s) now ENABLE + FORCE with the tenant_isolation policy', n;
END
$$;

-- The tenant REGISTRY itself is keyed by `id`, not `tenant_id`. It carries per-tenant settings and
-- `event_ingest_token`, so a tenant-scoped query must see its OWN row and nothing else. The public
-- doors (login by slug/email, signup, domain resolution) run in the service scope, so resolution
-- before a tenant is known still works.
ALTER TABLE public.tenants ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.tenants FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.tenants;
CREATE POLICY tenant_isolation ON public.tenants
    FOR ALL
    USING (id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ── 5. the hot paths: a tenant-leading index wherever one is missing ─────────────────────────
-- A policy filter is a WHERE clause: without a (tenant_id, …) index every read scans the table.
-- Only created when NO existing index already leads with tenant_id, so this never duplicates the
-- 255 tenant-leading indexes the schema already carries.
DO $$
DECLARE
    t text;
    made int := 0;
BEGIN
    FOR t IN
        SELECT c.relname
          FROM pg_class c
          JOIN pg_namespace ns ON ns.oid = c.relnamespace
         WHERE ns.nspname = 'public'
           AND c.relkind = 'r'
           AND c.relname <> '_sqlx_migrations'
           AND EXISTS (SELECT 1 FROM information_schema.columns ic
                        WHERE ic.table_schema = 'public'
                          AND ic.table_name = c.relname
                          AND ic.column_name = 'tenant_id')
    LOOP
        IF NOT EXISTS (
            SELECT 1
              FROM pg_index i
             WHERE i.indrelid = format('public.%I', t)::regclass
               AND EXISTS (SELECT 1 FROM pg_attribute a
                            WHERE a.attrelid = i.indrelid AND a.attnum = i.indkey[0]
                              AND a.attname = 'tenant_id'))
        THEN
            EXECUTE format('CREATE INDEX IF NOT EXISTS %I ON public.%I (tenant_id)',
                           t || '_tenant_id_idx', t);
            made := made + 1;
        END IF;
    END LOOP;
    RAISE NOTICE 'rls: % tenant-leading index(es) created', made;
END
$$;

-- The three lists a console opens newest-first on every visit.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['contacts', 'deals', 'tasks', 'tickets', 'private_email_messages',
                             'outbound_messages', 'audit_logs', 'events', 'notifications']
    LOOP
        IF to_regclass(format('public.%I', t)) IS NOT NULL
           AND EXISTS (SELECT 1 FROM information_schema.columns
                        WHERE table_schema = 'public' AND table_name = t AND column_name = 'created_at')
        THEN
            EXECUTE format(
                'CREATE INDEX IF NOT EXISTS %I ON public.%I (tenant_id, created_at DESC)',
                t || '_tenant_created_idx', t);
        END IF;
    END LOOP;
END
$$;

-- ── 6. the migration refuses to "succeed" with a gap ────────────────────────────────────────
-- A table that holds tenant rows but answers no policy is a hole; say so instead of shipping it.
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
    RAISE NOTICE 'rls: every tenant table is ENABLE + FORCE ROW LEVEL SECURITY';
END
$$;
