-- 334_lead_scoring_spec.sql — the lead-scoring spec, built ON the engine that already exists.
--
-- RANGE: every contact scores 0-100 = FIT (max 30) + ENGAGEMENT (max 70).
-- BANDS: Hot >= 70, Warm 40-69, Cool 15-39, Cold < 15.
-- POINTS FADE: full for 14 days, half until day 30, zero after (computed from score_history).
-- READY NOW: a booking / quote request / inbound call shows HOT for 72 hours (scores.ready_until).
-- CLICKS CAP at 25 points per 30 rolling days; a repeated click on the same link in the same day
-- scores nothing (score_history.dedupe_key, unique per tenant).
-- ON FOR EVERY ACCOUNT: score_rule_templates is the ONE default rule book; every workspace gets
-- its own copy in score_rules ONCE (scoring_settings records the seed), editable afterwards.
--
-- What this adds (all additive; safe to re-run):
--   a. scoring_settings — one row per seeded workspace (the "already seeded" marker).
--   b. score_rule_templates — the default rule book seeded from the spec numbers.
--   c. scores.fit_score / scores.engagement_score / scores.ready_until.
--   d. score_history.dedupe_key + a unique index (tenant_id, dedupe_key).
--   e. every existing workspace: scoring_settings row + its score_rules copy.
--   f. existing category names remapped onto the new band vocabulary.

-- a. scoring_settings -------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.scoring_settings (
    tenant_id uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    seeded_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.scoring_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.scoring_settings FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.scoring_settings;
CREATE POLICY tenant_isolation ON public.scoring_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- b. score_rule_templates (GLOBAL template — never written by a tenant's own edits) ------------

CREATE TABLE IF NOT EXISTS public.score_rule_templates (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    seed_key text NOT NULL UNIQUE,
    name varchar(200) NOT NULL,
    event_type varchar(100) NOT NULL,
    points integer NOT NULL,
    direction varchar(20) NOT NULL DEFAULT 'add',
    sort_order integer NOT NULL DEFAULT 100,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO public.score_rule_templates (seed_key, name, event_type, points, direction, sort_order) VALUES
    ('link_clicked',        'Link clicked',       'link_clicked',        5,  'add',      10),
    ('pricing_click',       'Pricing click',      'pricing_click',       12, 'add',      20),
    ('survey_click',        'Survey click',       'survey_click',        5,  'add',      30),
    ('campaign_completed',  'Campaign completed', 'campaign_completed',  15, 'add',      40),
    ('booking_completed',   'Booking booked',     'booking_completed',   30, 'add',      50),
    ('quote_requested',     'Quote request',      'quote_requested',     25, 'add',      60),
    ('reply_received',      'Replied to email',   'reply_received',      20, 'add',      70),
    ('missed_appointment',  'Missed appointment', 'missed_appointment',  15, 'subtract', 80)
ON CONFLICT (seed_key) DO NOTHING;

-- b2. score_rules.is_default — a seeded product default, not an operator's own criterion ---------
-- The plan's rule ceiling (`limit_scoring_rules`) counts the OPERATOR'S criteria; the seeded
-- defaults are product defaults and must never fill a customer's quota.

ALTER TABLE public.score_rules ADD COLUMN IF NOT EXISTS is_default boolean NOT NULL DEFAULT false;

-- c. scores: the two halves and the ready-now window ------------------------------------------

ALTER TABLE public.scores ADD COLUMN IF NOT EXISTS fit_score integer NOT NULL DEFAULT 0;
ALTER TABLE public.scores ADD COLUMN IF NOT EXISTS engagement_score integer NOT NULL DEFAULT 0;
ALTER TABLE public.scores ADD COLUMN IF NOT EXISTS ready_until timestamptz;

-- d. score_history: the idempotency key (one click per link per day, one completion per link) ---

ALTER TABLE public.score_history ADD COLUMN IF NOT EXISTS dedupe_key text;
CREATE UNIQUE INDEX IF NOT EXISTS score_history_dedupe_key_uniq
    ON public.score_history (tenant_id, dedupe_key)
    WHERE dedupe_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_score_history_contact_created
    ON public.score_history (contact_id, created_at DESC);

-- e. every existing workspace gets the defaults ONCE ------------------------------------------

INSERT INTO public.scoring_settings (tenant_id)
SELECT t.id FROM public.tenants t
ON CONFLICT (tenant_id) DO NOTHING;

INSERT INTO public.score_rules (id, tenant_id, name, event_type, points, direction, is_active, description, is_default)
SELECT gen_random_uuid(), s.tenant_id, tpl.name, tpl.event_type, tpl.points, tpl.direction, true,
       'Default rule — change the points or switch it off in Lead Scoring', true
  FROM public.scoring_settings s
 CROSS JOIN public.score_rule_templates tpl
 WHERE NOT EXISTS (
     SELECT 1 FROM public.score_rules r
      WHERE r.tenant_id = s.tenant_id AND r.event_type = tpl.event_type
 );

-- f. old category vocabulary -> bands ---------------------------------------------------------

UPDATE public.scores SET category = CASE
    WHEN total_score >= 70 THEN 'hot'
    WHEN total_score >= 40 THEN 'warm'
    WHEN total_score >= 15 THEN 'cool'
    ELSE 'cold' END
 WHERE category IN ('interested', 'qualified', 'hot', 'sold');

UPDATE public.contacts SET score_category = CASE
    WHEN score >= 70 THEN 'hot'
    WHEN score >= 40 THEN 'warm'
    WHEN score >= 15 THEN 'cool'
    ELSE 'cold' END
 WHERE score_category IN ('interested', 'qualified', 'hot', 'sold');
