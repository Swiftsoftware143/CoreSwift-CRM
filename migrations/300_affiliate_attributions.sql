-- 300_affiliate_attributions.sql — affiliate attribution lives on the (PERSON, PRODUCT) pair,
-- write-once (kanban t_18083483; David, 2026-12-14: ONE PERSON, ONE RECORD, ONE AFFILIATE PER
-- SOFTWARE).
--
-- WHY. Until now CoreSwift recorded "who referred this account" in ONE column on the account row
-- (`tenants.referred_by_affiliate_id`, migration 293). Three things that column cannot say:
--
--   * A person who arrives through a DIFFERENT affiliate for a DIFFERENT software. The account is
--     one; the attribution is per (person, product). With one column the second product's affiliate
--     was refused as `already_attributed` — the first affiliate kept a credit for software they
--     never referred (an affiliate for app A taking credit for app B), and the second was dropped.
--   * A person who is not (yet) a CoreSwift account. Attribution is a fact about the person and the
--     software; it does not need an account row to exist.
--   * The demo/free signup who later has several team users. The person is the ADDRESS — one
--     email, one record — never one user row among several.
--
-- THE RULE THIS TABLE ENFORCES (by construction, not by a pre-check):
--   * ONE row per (person_email, product) — the unique index below. First touch wins: every writer
--     does INSERT … ON CONFLICT (person_email, product) DO NOTHING and NO code path updates
--     affiliate_id, so a later affiliate can never overwrite the first on the same product.
--   * ONE person, one record: `person_email` is the normalized (trimmed, lowercased) address — the
--     same identity `users.lower(email)` already declares unique (migration 264).
--   * PER SOFTWARE: `product` is the fleet's software slug (`affiliate_products.source_app` in the
--     flagship, e.g. `coreswift`). An attribution for one product says nothing about any other.
--   * The money path reads ONLY its own product's row: CoreSwift's checkout field and its upgrade
--     event carry the affiliate of `(owner email, 'coreswift')` and nothing else.
--
-- BACKFILL: every account attributed under the old column gets its equivalent pair row, so no
-- existing credit is lost and the column stays a derived mirror for the `coreswift` product.
--
-- IDEMPOTENT: CREATE … IF NOT EXISTS, ON CONFLICT DO NOTHING, guarded policy rebuilds — the boot
-- runner re-runs this file once on every start.

CREATE TABLE IF NOT EXISTS affiliate_attributions (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The person. Normalized lowercase exactly as `users.email` stores it; one email = one person.
    person_email text NOT NULL,
    -- The software (fleet product slug). One row per (person, product) — see the unique index.
    product      text NOT NULL,
    -- The affiliate (a UUID minted by the flagship's affiliate ledger). Never rewritten.
    affiliate_id uuid NOT NULL,
    -- The person's CoreSwift account, when one exists. NULL for a person who has no account here
    -- yet (the attribution is still a fact about the person and the product).
    tenant_id    uuid REFERENCES tenants(id) ON DELETE SET NULL,
    -- How the row got here: the signed provisioning receiver, or the one-time backfill of the
    -- account column. Named so a reader can tell a recovered credit from a live one.
    source       text NOT NULL DEFAULT 'provision',
    created_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT affiliate_attributions_person_email_lower CHECK (person_email = lower(person_email)),
    CONSTRAINT affiliate_attributions_product_lower CHECK (product = lower(product)),
    CONSTRAINT affiliate_attributions_source_known CHECK (source IN ('provision', 'backfill'))
);

-- THE RULE AS AN INDEX: one attribution per (person, product). A second affiliate for the same
-- pair conflicts here and the writer's DO NOTHING leaves the first in place.
CREATE UNIQUE INDEX IF NOT EXISTS idx_affiliate_attributions_person_product
    ON affiliate_attributions (person_email, product);

-- "Who did this affiliate bring in?" — the same lookup the flagship's ledger answers.
CREATE INDEX IF NOT EXISTS idx_affiliate_attributions_affiliate
    ON affiliate_attributions (affiliate_id);

-- The checkout reads the row by the account it is charging.
CREATE INDEX IF NOT EXISTS idx_affiliate_attributions_tenant
    ON affiliate_attributions (tenant_id)
    WHERE tenant_id IS NOT NULL;

-- Backfill the one column this table replaces (product `coreswift`, the software CoreSwift sells).
-- The person is the account's owner user; an account with no owner user has no address to key on
-- and is skipped (there are none — every minted account writes an owner).
INSERT INTO affiliate_attributions (person_email, product, affiliate_id, tenant_id, source)
SELECT lower(u.email), 'coreswift', t.referred_by_affiliate_id, t.id, 'backfill'
  FROM tenants t
  JOIN users u ON u.tenant_id = t.id AND u.role = 'owner'
 WHERE t.referred_by_affiliate_id IS NOT NULL
   AND u.email IS NOT NULL
ON CONFLICT (person_email, product) DO NOTHING;

-- Row-level security, the standard tenant_isolation policy (see migrations/294 and 292). The
-- receiver is an internal route and runs in the SERVICE scope (`app.service = 'on'`) so it can
-- write a row whose tenant_id is still NULL; a workspace sees only its own rows; no scope sees
-- nothing (fail closed). No policy grants an UPDATE of affiliate_id to any caller.
ALTER TABLE affiliate_attributions ENABLE ROW LEVEL SECURITY;
ALTER TABLE affiliate_attributions FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON affiliate_attributions;
CREATE POLICY tenant_isolation ON affiliate_attributions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE affiliate_attributions IS
    'Affiliate attribution per (person_email, product), write-once: one row per pair, first touch '
    'wins, never updated. Replaces tenants.referred_by_affiliate_id as the source of truth for '
    'CoreSwift''s money path (migration 300, kanban t_18083483).';
COMMENT ON COLUMN affiliate_attributions.person_email IS
    'The normalized (lowercased) address = the one person record; users.email is unique on the '
    'same value (migration 264).';
COMMENT ON COLUMN affiliate_attributions.product IS
    'Fleet software slug (affiliate_products.source_app). An affiliate credited for one product '
    'takes no credit for another.';
