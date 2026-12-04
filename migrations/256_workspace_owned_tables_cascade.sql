-- 256_workspace_owned_tables_cascade.sql — destroying a workspace must take its content with it
-- kanban t_777c69e9, measured 2026-12-04.
--
-- THE DEFECT (measured on live coreswift_crm)
-- `tenant_purge::delete_tenant` is ONE `DELETE FROM tenants`: every child that references
-- `tenants` does so with ON DELETE CASCADE (091/088/092), so a workspace and its data go together.
-- But NINETEEN workspace-owned tables carry a `tenant_id` and NO foreign key at all — most were
-- created by 253_growth_tools and the files after it — so their rows silently SURVIVED the delete.
--
-- The one that bites is `prequal_forms`: `prequal_forms_slug_public` is UNIQUE on `lower(slug)`
-- GLOBALLY (a public form is looked up by slug alone), so an orphan form left by a deleted
-- workspace made EVERY other workspace that asked for that address answer
--   500 {"message":"Database error"}  (duplicate key value violates unique constraint
--   prequal_forms_slug_public)
-- while `GET /api/public/growth/prequal/<slug>` kept serving a form whose workspace no longer
-- existed. Measured through the real routes (audits/t_777c69e9/pre.json): workspace deleted ->
-- prequal_forms 1 row and prequal_submissions 1 row stay; public URL 200; re-using the slug under
-- another workspace 500.
--
-- THE ARM: ON DELETE CASCADE for all nineteen. `tenant_id` IS the ownership pointer — every reader
-- scopes by it, a workspace can never be narrowed to see another's rows, so a row whose workspace
-- is gone is UNREACHABLE CONTENT, not preserved data. The column is NOT NULL everywhere, so
-- SET NULL is not even available.
--
-- ORPHANS ALREADY ON LIVE (measured before this file; the parent workspace was deleted earlier):
--     contact_enrichment            116 rows
--     helpdesk_ticket_counters       50 rows
--     personal_api_key_reveals        2 rows
--     the other sixteen               0 rows
-- They are deleted below — unreachable by construction — so the new edges can be added VALID
-- instead of NOT VALID (a NOT VALID edge would leave the junk in place and make the later
-- `VALIDATE CONSTRAINT` fail forever). Nothing here touches a row whose workspace still exists.
--
-- WHERE THIS LIST COMES FROM (not from memory): the catalog query
--   pg_class/pg_attribute where attname='tenant_id' and no contype='f' constraint covers that
--   attribute, restricted to public base tables -> 19 rows, the array below.
--
-- GUARDED so it is a no-op on a database that already has the edge (a re-run, or a from-zero build
-- whose later file already declares it): the ADD is skipped when a foreign key already covers
-- `tenant_id`, and the DELETE only ever removes rows whose `tenants` parent is absent.

DO $migration$
DECLARE
    owned text[] := ARRAY[
        'client_report_shares', 'contact_attribution', 'contact_enrichment', 'feedback',
        'fit_scores', 'growth_settings', 'helpdesk_kb_views', 'helpdesk_kb_votes',
        'helpdesk_sla_events', 'helpdesk_ticket_counters', 'integration_mapping_runs',
        'integration_mappings', 'keyword_triggers', 'outreach_drafts', 'personal_api_key_reveals',
        'prequal_forms', 'prequal_submissions', 'tag_sync_toggles', 'task_templates'
    ];
    t          text;
    cleaned    bigint;
    total      bigint := 0;
    has_edge   boolean;
    conname    text;
BEGIN
    FOREACH t IN ARRAY owned LOOP
        IF to_regclass(format('public.%I', t)) IS NULL THEN
            RAISE NOTICE 't_777c69e9: % does not exist here - skipped', t;
            CONTINUE;
        END IF;

        -- 1. orphan cleanup: rows whose workspace is already gone (unreachable, so unreadable too)
        EXECUTE format(
            'DELETE FROM public.%I x WHERE x.tenant_id IS NOT NULL'
            '  AND NOT EXISTS (SELECT 1 FROM public.tenants p WHERE p.id = x.tenant_id)', t);
        GET DIAGNOSTICS cleaned = ROW_COUNT;
        total := total + cleaned;
        IF cleaned > 0 THEN
            RAISE NOTICE 't_777c69e9: % orphan row(s) removed from %', cleaned, t;
        END IF;

        -- 2. the edge itself, unless a foreign key already covers tenant_id
        SELECT EXISTS (
            SELECT 1 FROM pg_constraint k
              JOIN pg_class c ON c.oid = k.conrelid
             WHERE c.relnamespace = 'public'::regnamespace
               AND c.relname = t
               AND k.contype = 'f'
               AND k.conkey = ARRAY[(
                     SELECT a.attnum FROM pg_attribute a
                      WHERE a.attrelid = c.oid AND a.attname = 'tenant_id')]
        ) INTO has_edge;

        IF has_edge THEN
            RAISE NOTICE 't_777c69e9: % already references tenants on tenant_id - skipped', t;
        ELSE
            conname := t || '_tenant_id_fkey';
            EXECUTE format('ALTER TABLE public.%I DROP CONSTRAINT IF EXISTS %I', t, conname);
            EXECUTE format(
                'ALTER TABLE public.%I ADD CONSTRAINT %I'
                ' FOREIGN KEY (tenant_id) REFERENCES public.tenants(id) ON DELETE CASCADE',
                t, conname);
            RAISE NOTICE 't_777c69e9: % now cascades from tenants', t;
        END IF;
    END LOOP;

    RAISE NOTICE 't_777c69e9: % orphan row(s) removed in total', total;
END
$migration$;
