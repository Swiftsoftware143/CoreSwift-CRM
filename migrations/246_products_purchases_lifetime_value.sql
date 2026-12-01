-- 246 — PRODUCTS, PURCHASES and the CONTACT↔ACCOUNT LINK (David, 2026-12-01)
--
-- Why (measured before this file): a workspace could see money in two places only — won opportunities
-- (`opportunities.value`) and paid booking orders (`booking_orders.total_cents`) — and could not answer
-- "what has this person ever spent with us?". There was no product catalogue, no purchase record per
-- contact, and no link from a contact to the ACCOUNT that contact represents. The linkage was also
-- missing in practice: 9 of 10 opportunities and 6 of 7 booking orders carried no contact at all, so any
-- lifetime figure computed today would read near zero and mislead.
--
-- Three pieces:
--   1. `products` — a workspace's own catalogue, one-off or recurring. This is the thing a TAG cannot be:
--      a tag can say "bought Starter Package" but only a product carries what that was worth.
--   2. `purchases` — one row per purchase, ALWAYS attached to a contact (NOT NULL on purpose: an
--      unattributed purchase is money that belongs to nobody, which is how a lifetime value becomes
--      fiction). `source` says where it came from so booking orders and deals can feed the same ledger
--      without inventing a second truth.
--   3. `contacts.tenant_ref` — which account this contact represents, so SwiftSoftware's own recurring
--      revenue (which lives against the tenant) can join to the person who bought it, without either
--      side being copied into the other.
--
-- Lifetime value is COMPUTED from paid purchases (plus recurring ones over time), never stored as a
-- drifting column — the same rule that made list member counts honest.

CREATE TABLE IF NOT EXISTS products (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    -- One-off sales and recurring ones are the same catalogue row; `interval` is what makes MRR possible.
    interval    text NOT NULL DEFAULT 'one_off'
                CHECK (interval IN ('one_off', 'monthly', 'quarterly', 'yearly')),
    price_cents bigint NOT NULL DEFAULT 0 CHECK (price_cents >= 0),
    currency    text NOT NULL DEFAULT 'USD',
    is_active   boolean NOT NULL DEFAULT true,
    note        text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS products_tenant_idx ON products (tenant_id, is_active, name);

CREATE TABLE IF NOT EXISTS purchases (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- NOT NULL is the whole point: a purchase with no contact cannot count toward anyone's value.
    contact_id    uuid NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    product_id    uuid REFERENCES products(id) ON DELETE SET NULL,
    -- The product NAME is copied so a renamed or deleted product never rewrites history.
    product_name  text NOT NULL,
    amount_cents  bigint NOT NULL DEFAULT 0,
    currency      text NOT NULL DEFAULT 'USD',
    status        text NOT NULL DEFAULT 'paid'
                  CHECK (status IN ('unpaid', 'paid', 'refunded')),
    interval      text NOT NULL DEFAULT 'one_off'
                  CHECK (interval IN ('one_off', 'monthly', 'quarterly', 'yearly')),
    -- Where this row came from, so booking orders, deals and hand entry share one ledger.
    source        text NOT NULL DEFAULT 'manual'
                  CHECK (source IN ('manual', 'booking', 'deal', 'subscription', 'import')),
    external_ref  text,
    paid_at       timestamptz,
    note          text,
    created_by    uuid,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS purchases_tenant_contact_idx ON purchases (tenant_id, contact_id, created_at DESC);
CREATE INDEX IF NOT EXISTS purchases_product_idx ON purchases (tenant_id, product_id);
-- One record per external thing, so feeding the same booking or deal twice cannot double-count a sale.
CREATE UNIQUE INDEX IF NOT EXISTS purchases_source_ref_uniq
    ON purchases (tenant_id, source, external_ref)
    WHERE external_ref IS NOT NULL;

-- Which ACCOUNT does this contact represent? Nullable: most contacts are ordinary people. This is what
-- lets a workspace that sells software see a customer's recurring revenue beside their one-off spend.
ALTER TABLE contacts ADD COLUMN IF NOT EXISTS tenant_ref uuid REFERENCES tenants(id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS contacts_tenant_ref_idx ON contacts (tenant_ref) WHERE tenant_ref IS NOT NULL;
