-- CLIENT PORTAL (David, 2026-11-30) — a client-facing workspace on portal.<customer-domain>,
-- with the FILES living in Cloudflare R2, never in Postgres.
--
-- Why this shape:
--
--   1. `portal_hosts` is the address book for the hostname: one row maps a CUSTOMER'S OWN domain
--      (xridedrivers.com) to the account that owns it, so `portal.xridedrivers.com` resolves to that
--      account from the Host header alone. It mirrors `calendar_hosts`, which already does this for
--      the booking calendar, so there is one pattern in the app for "a hostname names an account".
--
--   2. `portal_files` holds METADATA ONLY — never bytes. The object lives in the private R2 bucket
--      `sws-portal-files` under `tenants/<tenant_id>/<random>/<filename>`; this row says whose it is,
--      what it is called, how big it is, and the SHA-256 the app computed after the upload. The
--      container binds only its binary and migrations/, so bytes written at run time die on restart —
--      and a customer document store inside Postgres would bloat the database, the backups and the
--      memory (the exact weight this card removes).
--
--   3. The row is written in two steps, `pending` then `stored`, because the browser uploads STRAIGHT
--      to R2 with a pre-signed PUT. A `pending` row is a reservation with a key; a `stored` row has
--      been verified by the app (HEAD for size/type, GET for the hash). A reservation that is never
--      completed is swept by `client_portal::sweep_stale_pending`, and its object deleted.
--
--   4. `opportunity_id` is SET NULL, not CASCADE: deleting a deal must never silently destroy a
--      document the client uploaded (unlike `deal_attachments`, which is a staff-only cache). The
--      contact FK IS cascade, because a contact is the client: when the client is erased their
--      documents go with them (the object is purged by the handler before the row is).

CREATE TABLE IF NOT EXISTS portal_hosts (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- The CUSTOMER'S OWN domain (apex), lower-case: `xridedrivers.com` means the portal is served at
    -- `portal.xridedrivers.com`. Stored without the `portal.` label so one row is one customer.
    domain      text NOT NULL,
    is_active   boolean NOT NULL DEFAULT true,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT portal_hosts_domain_lower CHECK (domain = lower(domain)),
    CONSTRAINT portal_hosts_domain_format CHECK (domain ~ '^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$'),
    -- The platform's own domains are not a customer's portal: `portal.coreswiftcrm.com` is this app's
    -- address, and a row claiming it would let one workspace answer another's host.
    CONSTRAINT portal_hosts_domain_not_platform CHECK (domain <> 'coreswiftcrm.com' AND domain NOT LIKE '%.coreswiftcrm.com')
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_portal_hosts_domain ON portal_hosts (lower(domain));
CREATE UNIQUE INDEX IF NOT EXISTS uq_portal_hosts_tenant ON portal_hosts (tenant_id);
CREATE INDEX IF NOT EXISTS idx_portal_hosts_active ON portal_hosts (tenant_id) WHERE is_active;

CREATE TABLE IF NOT EXISTS portal_files (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id         uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- The client. Cascade: erasing the client erases their documents (the OBJECT is purged by
    -- `client_portal::purge_contact` before this row is deleted).
    contact_id        uuid REFERENCES contacts(id) ON DELETE CASCADE,
    -- The deal it was filed against, when the client picked one. SET NULL: deleting a deal must not
    -- destroy a client's document.
    opportunity_id    uuid REFERENCES opportunities(id) ON DELETE SET NULL,
    filename          text NOT NULL,
    content_type      text NOT NULL DEFAULT 'application/octet-stream',
    size_bytes        bigint NOT NULL DEFAULT 0,
    -- Computed by the APP from the stored object (never trusted from the caller) at `complete`.
    sha256            text,
    -- The object's key in the private bucket, always `tenants/<tenant_id>/<random>/<filename>`.
    r2_key            text NOT NULL,
    status            text NOT NULL DEFAULT 'pending',
    uploaded_by_kind  text NOT NULL DEFAULT 'client',
    uploaded_by_email text,
    created_at        timestamptz NOT NULL DEFAULT now(),
    stored_at         timestamptz,
    CONSTRAINT portal_files_status_valid CHECK (status IN ('pending', 'stored')),
    CONSTRAINT portal_files_kind_valid CHECK (uploaded_by_kind IN ('client', 'team')),
    CONSTRAINT portal_files_size_valid CHECK (size_bytes >= 0 AND size_bytes <= 52428800)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_portal_files_key ON portal_files (r2_key);
CREATE INDEX IF NOT EXISTS idx_portal_files_tenant ON portal_files (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_portal_files_contact ON portal_files (tenant_id, contact_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_portal_files_pending ON portal_files (created_at) WHERE status = 'pending';

-- The message the client's sign-in link arrives in. Seeded as a DEFAULT so every workspace has it
-- without configuring a template first; a workspace that wants its own wording overrides it like any
-- other template (the same shape as the support portal's `support_portal_link`).
INSERT INTO email_templates (id, template_type, name, subject, body, is_default, created_at, updated_at)
SELECT gen_random_uuid(), 'client_portal_link', 'Client portal sign-in link',
       'Your sign-in link',
       E'Hello,\n\nUse this link to open your client portal — your projects, your files and your messages with us. It works once and expires in 30 minutes:\n\n{{link}}\n\nIf you did not ask for this, you can ignore this message.\n',
       true, now(), now()
WHERE NOT EXISTS (
    SELECT 1 FROM email_templates WHERE template_type = 'client_portal_link'
);

-- ── THE FEATURE IS THE ADMIN'S TO ASSIGN (David, 2026-11-30) ─────────────────────────────────
--
-- "as the admin I should be able to assign this feature to whatever plan that I want." The client
-- portal is therefore a row in the SAME module catalogue every other gated capability lives in, so
-- it appears in the admin plan/feature editor with a per-plan on/off, and one workspace can be
-- granted it without touching the plan (`tenant_plans.feature_overrides`, the existing override
-- route). NOTHING is granted to any plan here: the operator decides, and until they do a workspace
-- on a plan sees the refusal sentence rather than a hidden button.
--
-- The door enforces this server-side (`client_portal::require_entitled`), on every client arm and on
-- the two operator writers, through `features::feature_gate_open` — the same resolution the console
-- checkbox writes, so the sentence a client gets and the box the operator ticks cannot disagree.
INSERT INTO modules (key, name, description, icon, sort_order, is_active)
SELECT
    'client_portal',
    'Client portal',
    'A private portal at portal.<your-domain> where each client signs in by emailed link and sees only their own projects, files and messages. Documents are stored in Cloudflare storage, never in the database.',
    '🗂️',
    250,
    true
WHERE NOT EXISTS (SELECT 1 FROM modules WHERE key = 'client_portal');
