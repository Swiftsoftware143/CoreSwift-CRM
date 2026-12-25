-- 318_agency_clients.sql — the SwiftImpact agency roster inside its OWN CoreSwift account
-- (Muse bus 9566/9567/9571/9572/9574; kanban t_000d7e38).
--
-- The Agency tab is an in-app screen that lives INSIDE the signed-in SwiftImpact Solutions
-- workspace (tenants.is_agency = true) and nowhere else:
--   * NOT public: no anonymous route, no public page, no signup;
--   * NOT a SwiftSoftware admin surface: no /api/admin/* arm lists or reads an agency client;
--     the platform admin reaches the roster ONLY by impersonating the SwiftImpact account,
--     where the tenant checks below answer for the impersonated workspace;
--   * SEPARATE from the portfolio module (portfolio_companies / portfolio sync — the owner's
--     own companies pushed to sibling apps). This table is the agency's CLIENTS, never the
--     owner's portfolio rows, and this migration touches nothing in the portfolio module.
--
-- A client row maps onto the ordinary CoreSwift records inside the SwiftImpact tenant:
--   business  -> companies.name      website -> companies.website (+ companies.domain host)
--   phone     -> companies.phone     email   -> companies.email
--   contact   -> contacts.first_name / last_name / email / phone / company_id
--   access_email stays ITS OWN column: it is the address the client's analytics-only login
--   (`users.role = client_analytics`) is created at; it never overwrites the contact's email
--   and never mints a second contact row (kanban t_000d7e38; CEO audit bus 9574).
--
--   agency_clients   the agency account's own client roster. Tenant table under the standard
--                    tenant_isolation policy (ENABLE + FORCE RLS). company_id / contact_id
--                    hold the resolved CoreSwift rows (find-or-create, validated in-handler
--                    against tenant_id); they are plain uuid links, not constraints, so the
--                    standard's leading-tenant_id index rule (D1) stays satisfied.
--   tenants.is_agency the ONE flag that opens the Agency tab inside the signed-in account.
--
-- Idempotent: safe on a re-run. Additive only.

ALTER TYPE user_role ADD VALUE IF NOT EXISTS 'client_analytics';

ALTER TABLE tenants ADD COLUMN IF NOT EXISTS is_agency boolean NOT NULL DEFAULT false;

COMMENT ON COLUMN tenants.is_agency IS
    'True for the ONE account that runs the Agency tab (SwiftImpact Solutions). The Agency tab lets that account keep its own client roster (agency_clients); it is never public and no platform-admin route lists those clients (Muse bus 9566/9567). Added 318.';

UPDATE tenants SET is_agency = true
 WHERE slug = 'swiftimpact-solutions' AND is_agency = false;

CREATE TABLE IF NOT EXISTS public.agency_clients (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id      uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    business       text NOT NULL,
    website        text,
    domain         text,
    contact_name   text,
    phone          text,
    email          text,
    access_email   text,
    company_id     uuid,
    contact_id     uuid,
    access_user_id uuid,
    status         text NOT NULL DEFAULT 'active',
    created_by     uuid,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT agency_clients_business_shape
        CHECK (char_length(btrim(business)) BETWEEN 1 AND 255),
    CONSTRAINT agency_clients_status_shape
        CHECK (status IN ('active', 'paused', 'archived'))
);

-- One client per access_email inside one agency (the analytics login is resolved by it).
-- Leads with tenant_id (rule 5 / D1).
CREATE UNIQUE INDEX IF NOT EXISTS agency_clients_access_email_uidx
    ON public.agency_clients (tenant_id, lower(access_email))
    WHERE access_email IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_agency_clients_tenant
    ON public.agency_clients (tenant_id, created_at DESC);

ALTER TABLE public.agency_clients ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.agency_clients FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.agency_clients;
CREATE POLICY tenant_isolation ON public.agency_clients
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.agency_clients IS
    'The agency account''s OWN client roster (migration 318, Muse bus 9566/9571/9572/9574). NOT tenants and NOT portfolio companies: reachable only inside the signed-in agency workspace (tenants.is_agency = true) at /api/agency/clients, or by impersonating that account. No platform-admin route lists or reads these rows. Tenant table under the standard tenant_isolation policy.';
COMMENT ON COLUMN public.agency_clients.tenant_id IS
    'The AGENCY workspace that owns this client row (tenants.is_agency = true) — the SwiftImpact Solutions account, never SwiftSoftware''s.';
COMMENT ON COLUMN public.agency_clients.access_email IS
    'The address the client''s analytics-only login (users.role = client_analytics) is created at. Its own column: it never overwrites the contact person''s email and never mints a second CoreSwift contact.';
COMMENT ON COLUMN public.agency_clients.company_id IS
    'The CoreSwift companies row this client''s business maps to (find-or-create on tenant_id + lower(name) OR domain). Plain tenant-scoped link, resolved by the agency handler.';
COMMENT ON COLUMN public.agency_clients.contact_id IS
    'The CoreSwift contacts row this client''s contact person maps to (find-or-create on the unique email, else name+company). Plain tenant-scoped link, resolved by the agency handler.';
COMMENT ON COLUMN public.agency_clients.status IS
    'active | paused | archived — the agency''s own bookkeeping label for the client.';
