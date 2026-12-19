-- Migration 308: seed the standard lead-temperature tags (hot / warm / cold) in EVERY account.
--
-- David 2026-12-19 (kanban t_6eb0d9fc, parent t_1ba76eeb): CoreSwift's half of the shared
-- vocabulary FunnelSwift migration 192 seeds as SYSTEM tags. CoreSwift tags are per-tenant
-- (`tags` has no is_system flag), so "a default tag in every account" is one row set per workspace:
-- backfilled here for the accounts that already exist, seeded inside the signup transaction for
-- every new account (`tags::temperature::seed_for_tenant_tx`), and swept by the worker for any
-- other door that mints a tenant (`tags::temperature::ensure_all`).
--
-- Names and colours are byte-identical to FunnelSwift 192 — hot #dc2626, warm #f59e0b,
-- cold #3b82f6 — so the tag sync matches 1:1 BY NAME and needs no mapping table.
--
-- All three sit in one EXCLUSIVE category ("Lead Temperature", is_exclusive = true): the group
-- rule migrations 223/229 already enforce from the database for every writer. The hottest-wins
-- ordering (a warm tag never cools a hot contact) is migration 309's trigger.
--
-- Idempotent: a replay changes nothing. An account that already holds a temperature tag keeps its
-- tag id (and therefore its assignments): only a case/whitespace variant of the word ("Hot") is
-- normalised to the canonical spelling, and its colour/category are backfilled.

DO $$
DECLARE
    v_tenant uuid;
    v_cat uuid;
    v_id uuid;
    v_name text;
    v_color text;
BEGIN
    FOR v_tenant IN SELECT id FROM tenants ORDER BY created_at LOOP
        -- ONE exclusive temperature group per account: reuse an existing exclusive group, then the
        -- legacy "Temperature" group, and only mint "Lead Temperature" when the account had none.
        SELECT c.id INTO v_cat
          FROM tag_categories c
         WHERE c.tenant_id = v_tenant
           AND lower(btrim(c.name)) IN ('lead temperature', 'temperature')
         ORDER BY c.is_exclusive DESC,
                  (lower(btrim(c.name)) = 'lead temperature') DESC,
                  c.created_at
         LIMIT 1;

        IF v_cat IS NULL THEN
            INSERT INTO tag_categories (id, tenant_id, name, color, is_exclusive)
            VALUES (gen_random_uuid(), v_tenant, 'Lead Temperature', '#f97316', true)
            ON CONFLICT (tenant_id, name) DO NOTHING
            RETURNING id INTO v_cat;
            IF v_cat IS NULL THEN
                SELECT id INTO v_cat
                  FROM tag_categories
                 WHERE tenant_id = v_tenant AND name = 'Lead Temperature'
                 LIMIT 1;
            END IF;
        ELSE
            UPDATE tag_categories SET is_exclusive = true
             WHERE id = v_cat AND is_exclusive IS NOT TRUE;
        END IF;

        FOR v_name, v_color IN
            SELECT n, c FROM (VALUES
                ('hot',  '#dc2626'),
                ('warm', '#f59e0b'),
                ('cold', '#3b82f6')
            ) AS v(n, c)
        LOOP
            v_id := NULL;

            SELECT t.id INTO v_id
              FROM tags t
             WHERE t.tenant_id = v_tenant AND t.name = v_name
             LIMIT 1;

            IF v_id IS NOT NULL THEN
                -- canonical row exists: backfill the default colour and the group
                UPDATE tags
                   SET color = v_color, category_id = v_cat, updated_at = NOW()
                 WHERE id = v_id;
            ELSE
                -- an older case spelling ("Hot") is the SAME word: rename it in place so its
                -- assignments follow and no twin is minted
                SELECT t.id INTO v_id
                  FROM tags t
                 WHERE t.tenant_id = v_tenant
                   AND lower(btrim(t.name)) = v_name
                 ORDER BY t.created_at
                 LIMIT 1;

                IF v_id IS NOT NULL THEN
                    UPDATE tags
                       SET name = v_name, color = v_color, category_id = v_cat, updated_at = NOW()
                     WHERE id = v_id;
                ELSE
                    INSERT INTO tags (id, tenant_id, name, color, category_id)
                    VALUES (gen_random_uuid(), v_tenant, v_name, v_color, v_cat)
                    ON CONFLICT (tenant_id, name) DO NOTHING;
                END IF;
            END IF;
        END LOOP;
    END LOOP;
END $$;
