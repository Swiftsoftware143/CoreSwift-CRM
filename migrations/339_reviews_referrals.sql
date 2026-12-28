-- 339_reviews_referrals.sql — JOB DONE -> review + referral requests, referral links and the
-- referral reward (kanban t_7b2f3629).
--
-- WHAT THIS ADDS (all additive; every statement is guarded so a re-run is a no-op):
--   a. `opportunities.job_done_at / job_done_by` and `booking_orders.job_done_at / job_done_by` —
--      the "Mark job done" mark on a deal and on a booking. `job_done_at` is stamped ONCE
--      (COALESCE) so the JobDone trigger fires once per job however many times the button is
--      pressed.
--   b. `contacts.referred_by_contact_id` — the person who sent this contact (the referral link's
--      owner). NULL for an ordinary contact.
--   c. `referral_links` — ONE personal link per contact (a short code in the path).
--   d. `referrals` — one row per referred person (a friend who arrived through a personal link):
--      pending, void_self (the referrer referred themselves — earns nothing) or qualified.
--      Unique per (tenant, referred_contact) so the same friend is ONE referral.
--   e. `referral_rewards` — the reward a referrer EARNS, ONE per referred person (unique
--      (tenant, referred_contact)), naming the IncentiveSwift campaign the workspace chose.
--      A reward is only ever written for a referral — never for a review.
--
-- No destructive statement in this file.

ALTER TABLE public.opportunities ADD COLUMN IF NOT EXISTS job_done_at timestamptz;
ALTER TABLE public.opportunities ADD COLUMN IF NOT EXISTS job_done_by uuid;
ALTER TABLE public.booking_orders ADD COLUMN IF NOT EXISTS job_done_at timestamptz;
ALTER TABLE public.booking_orders ADD COLUMN IF NOT EXISTS job_done_by uuid;

CREATE INDEX IF NOT EXISTS idx_opportunities_job_done_at
    ON public.opportunities (tenant_id, job_done_at) WHERE job_done_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_booking_orders_job_done_at
    ON public.booking_orders (tenant_id, job_done_at) WHERE job_done_at IS NOT NULL;

COMMENT ON COLUMN public.opportunities.job_done_at IS
    'When the operator marked this deal''s job done (kanban t_7b2f3629). Stamped once — the JobDone automation trigger fires from it.';
COMMENT ON COLUMN public.booking_orders.job_done_at IS
    'When the operator marked this booking''s job done (kanban t_7b2f3629). Stamped once — the JobDone automation trigger fires from it.';

ALTER TABLE public.contacts ADD COLUMN IF NOT EXISTS referred_by_contact_id uuid;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'contacts_referred_by_contact_id_fkey'
    ) THEN
        ALTER TABLE public.contacts
            ADD CONSTRAINT contacts_referred_by_contact_id_fkey
            FOREIGN KEY (referred_by_contact_id) REFERENCES public.contacts(id) ON DELETE SET NULL;
    END IF;
END $$;

CREATE INDEX IF NOT EXISTS idx_contacts_referred_by
    ON public.contacts (tenant_id, referred_by_contact_id)
    WHERE referred_by_contact_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS public.referral_links (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    code       text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT referral_links_tenant_contact_key UNIQUE (tenant_id, contact_id),
    CONSTRAINT referral_links_code_key UNIQUE (code)
);

ALTER TABLE public.referral_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.referral_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.referral_links;
CREATE POLICY tenant_isolation ON public.referral_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.referrals (
    id                   uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id            uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    referrer_contact_id  uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    referred_contact_id  uuid REFERENCES public.contacts(id) ON DELETE SET NULL,
    referred_name        text,
    referred_email       text,
    referred_phone       text,
    code                 text,
    status               text NOT NULL DEFAULT 'pending'
                         CHECK (status IN ('pending', 'void_self', 'qualified')),
    self_referral        boolean NOT NULL DEFAULT false,
    qualified_via        text CHECK (qualified_via IN ('books', 'buys')),
    qualified_ref        text,
    qualified_at         timestamptz,
    created_at           timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.referrals ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.referrals FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.referrals;
CREATE POLICY tenant_isolation ON public.referrals
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ONE referral per referred person: a second arrival through any link is the same referral.
CREATE UNIQUE INDEX IF NOT EXISTS uq_referrals_referred_contact
    ON public.referrals (tenant_id, referred_contact_id)
    WHERE referred_contact_id IS NOT NULL AND NOT self_referral;
CREATE INDEX IF NOT EXISTS idx_referrals_referrer
    ON public.referrals (tenant_id, referrer_contact_id, created_at DESC);

CREATE TABLE IF NOT EXISTS public.referral_rewards (
    id                          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id                   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    referral_id                 uuid NOT NULL REFERENCES public.referrals(id) ON DELETE CASCADE,
    referrer_contact_id         uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    referred_contact_id         uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    trigger                     text NOT NULL CHECK (trigger IN ('books', 'buys')),
    trigger_ref                 text,
    incentiveswift_campaign_id  uuid,
    incentiveswift_campaign_name text,
    incentiveswift_campaign_url text,
    status                      text NOT NULL DEFAULT 'issued',
    created_at                  timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.referral_rewards ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.referral_rewards FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.referral_rewards;
CREATE POLICY tenant_isolation ON public.referral_rewards
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ONE reward per referred person, whatever fires twice.
CREATE UNIQUE INDEX IF NOT EXISTS uq_referral_rewards_referred
    ON public.referral_rewards (tenant_id, referred_contact_id);
CREATE INDEX IF NOT EXISTS idx_referral_rewards_referrer
    ON public.referral_rewards (tenant_id, referrer_contact_id, created_at DESC);

COMMENT ON TABLE public.referral_rewards IS
    'A referral reward earned by the referring customer when the person they sent books or buys (kanban t_7b2f3629). One per referred person. The reward is the IncentiveSwift campaign the workspace picked. NEVER written for a review.';
