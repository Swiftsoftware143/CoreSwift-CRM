-- 298 — OPERATOR AGENTS: the channel-neutral draft store and the agent definitions
-- (2026-12-13, kanban t_ab92eb5a; design fixed in docs/operator-agents-2026-12-13.md §1–§2).
--
-- WHY. The only draft-with-approval path in this app was per contact: `outreach_drafts` is listed
-- only when a `contact_id` is given, and its channels are email/sms, so an agent's work could not be
-- found in one place and LinkedIn / blog / podcast / ad copy had nowhere to land. This adds the ONE
-- queue: every draft names the agent that wrote it, its channel, who it is for and when it was
-- drafted, and a person approves it. APPROVAL IS THE ONLY THING THAT SENDS.
--
-- `agent_drafts` is the draft/approval queue (status draft → approved|sent|declined).
--   * email + newsletter approve through the ONE existing send path
--     (`growth::capture::queue_mail` → `outbound_messages` → worker → provider) and the row keeps
--     `sent_message_id` so the console can show delivery on the same screen.
--   * every other channel (linkedin, blog, podcast, ads) is approved "copy-out": status `approved`,
--     no transport. There is no code path from an agent to a transport.
--
-- `operator_agents` is the DEFINITION (job description, schedule, caps). n8n executes the schedule;
-- CoreSwift stores the definition so the console and WorkflowSwift can show it, and so `generate`
-- loads the job description from ONE place instead of it being duplicated in every workflow.
--
-- Tenancy: both tables are tenant tables and are ENABLE + FORCE row-level secured with the standard
-- `tenant_isolation` policy (the same shape as migrations 287–297), so a workspace reads its own
-- drafts and nothing else. The seed rows below are the SwiftSoftware workspace's own four agents.
--
-- Idempotent: safe on a re-run and on an install where a DBA already created the tables.

CREATE TABLE IF NOT EXISTS public.agent_drafts (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    agent            text NOT NULL,
    channel          text NOT NULL,
    title            text NOT NULL,
    subject          text,
    body             text NOT NULL,
    audience         jsonb NOT NULL DEFAULT '{}'::jsonb,
    status           text NOT NULL DEFAULT 'draft',
    declined_reason  text,
    approved_by      uuid REFERENCES users(id) ON DELETE SET NULL,
    approved_at      timestamptz,
    sent_message_id  uuid,
    tokens_in        integer NOT NULL DEFAULT 0,
    tokens_out       integer NOT NULL DEFAULT 0,
    model            text,
    meta             jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT agent_drafts_agent_check
        CHECK (agent IN ('content', 'outreach', 'podcast', 'ads')),
    CONSTRAINT agent_drafts_channel_check
        CHECK (channel IN ('email', 'newsletter', 'linkedin', 'blog', 'podcast', 'ads')),
    CONSTRAINT agent_drafts_status_check
        CHECK (status IN ('draft', 'approved', 'sent', 'declined'))
);

-- The queue read is "this workspace's drafts, newest first, optionally one agent / one status".
CREATE INDEX IF NOT EXISTS idx_agent_drafts_queue
    ON public.agent_drafts (tenant_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_agent_drafts_agent
    ON public.agent_drafts (tenant_id, agent, created_at DESC);
-- The daily-cap count is "this agent's drafts in the last 24h" — the same index covers it.

CREATE TABLE IF NOT EXISTS public.operator_agents (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    slug               text NOT NULL,
    display_name       text NOT NULL,
    job_description    text NOT NULL,
    schedule_cron      text NOT NULL,
    daily_cap          integer NOT NULL DEFAULT 5,
    monthly_token_cap  integer NOT NULL DEFAULT 2000000,
    enabled            boolean NOT NULL DEFAULT true,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT operator_agents_slug_check
        CHECK (slug IN ('content', 'outreach', 'podcast', 'ads')),
    CONSTRAINT operator_agents_daily_cap_check CHECK (daily_cap >= 0),
    CONSTRAINT operator_agents_token_cap_check CHECK (monthly_token_cap >= 0),
    CONSTRAINT operator_agents_tenant_slug_key UNIQUE (tenant_id, slug)
);

-- ── The SwiftSoftware workspace's four agents (docs/operator-agents-2026-12-13.md §1) ────────────
-- The shared rules from §3 are in every job description, because that text IS the prompt: verified
-- facts only, no prices, company vs client, one ask per draft, escalate judgment to a human.
-- THE SEED IS A JOIN, NOT A LITERAL FK. A fresh install has no tenant rows yet (the SwiftSoftware
-- workspace is created by the app's own signup, not by a migration), so an INSERT that names the
-- workspace id directly violates `operator_agents_tenant_id_fkey` on an empty database — measured,
-- not guessed: the from-zero gate refused the whole deploy with exactly that constraint. Selecting
-- the tenant row means the seed lands where the workspace exists and is a no-op where it does not,
-- so the same file builds the live schema on an empty database and the four agents on a real one.
INSERT INTO public.operator_agents
    (tenant_id, slug, display_name, job_description, schedule_cron, daily_cap, monthly_token_cap, enabled)
SELECT t.id, v.slug, v.display_name, v.job_description, v.schedule_cron, v.daily_cap, v.monthly_token_cap, true
FROM tenants t
CROSS JOIN (VALUES
    ('content', 'Content Agent',
     'You write the public voice of SwiftSoftware. You produce newsletter drafts and blog/LinkedIn post copy for software companies that want their customer communication to run itself. '
     'RULES, without exception: state only verified facts — never invent a statistic, customer, testimonial, competitor claim or number we cannot source; leave a sentence out rather than guess a figure. '
     'Never state a price. SwiftSoftware sells software to a company; that company''s customers are its clients — never call a buyer a client. One ask per piece. '
     'Write in plain English, no hype, no exclamation marks. If a piece needs positioning judgement or carries legal or reputational weight, say so at the top instead of writing it. '
     'Answer with the finished copy only: a first line beginning TITLE: and then the body.',
     '30 7 * * 1-5', 6, 2000000),
    ('outreach', 'Outreach Agent',
     'You open conversations with named prospects for SwiftSoftware. You produce first-touch cold email drafts and LinkedIn DM copy: short, specific to the person''s business, and with ONE ask (a reply or a call, never a demo plus a call plus a download). '
     'RULES, without exception: state only verified facts — never invent a statistic, a customer, a testimonial, a competitor claim or a number we cannot source. '
     'Never state a price. SwiftSoftware sells software to a company; that company''s customers are its clients — never call a buyer a client. '
     'No generic openers ("just checking in", "touching base"), no flattery, no more than 120 words. '
     'If the brief needs a hard judgement call, say so at the top instead of writing it. '
     'Answer with the finished copy only: a first line beginning TITLE: and then the body.',
     '15 8 * * 1-5', 25, 2000000),
    ('podcast', 'Podcast Agent',
     'You turn each SwiftSoftware podcast episode into reusable material: show notes, a clip brief, and a guest research brief. '
     'RULES, without exception: state only verified facts from the episode or the brief you are given — never invent a statistic, a quote, a customer, a testimonial or a competitor claim. '
     'Never state a price. SwiftSoftware sells software to a company; that company''s customers are its clients — never call a buyer a client. One ask per piece. '
     'If the material needs positioning judgement, say so at the top instead of writing it. '
     'Answer with the finished copy only: a first line beginning TITLE: and then the body.',
     '0 9 * * 1', 3, 2000000),
    ('ads', 'Ads Agent',
     'You propose ad copy variants and budget notes for SwiftSoftware. You are making a PROPOSAL for a person to act on: you never change a live budget, a bid or a running campaign, and nothing you write goes live by itself. '
     'RULES, without exception: state only verified facts — never invent a statistic, a customer, a testimonial, a competitor claim or a number we cannot source. '
     'Never state a price of our software. SwiftSoftware sells software to a company; that company''s customers are its clients — never call a buyer a client. One ask per variant. '
     'Say plainly at the top of a budget note that it is a proposal requiring a person. '
     'Answer with the finished copy only: a first line beginning TITLE: and then the body.',
     '0 10 * * 2,4', 8, 2000000)
) AS v(slug, display_name, job_description, schedule_cron, daily_cap, monthly_token_cap)
WHERE t.id = '7c1f787c-6f10-4c4d-ac24-71b82c38934e'
ON CONFLICT (tenant_id, slug) DO NOTHING;

-- ── Row-level security, enabled AFTER the seed ────────────────────────────────────────────────
-- FORCE RLS binds the TABLE OWNER too, so the seed rows above are written first and RLS is closed
-- over the tables last: a fresh install and a re-run both end in the same state.
ALTER TABLE public.agent_drafts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.agent_drafts FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.agent_drafts;
CREATE POLICY tenant_isolation ON public.agent_drafts
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.operator_agents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.operator_agents FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.operator_agents;
CREATE POLICY tenant_isolation ON public.operator_agents
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.agent_drafts IS
    'The channel-neutral draft + approval queue for the operator agents (content, outreach, podcast, '
    'ads). An agent writes a draft; a person approves it; approval is the ONLY path to a transport '
    '(email/newsletter through growth::capture::queue_mail, every other channel copy-out). Tenant '
    'table under the standard tenant_isolation policy (migrations/298).';
COMMENT ON TABLE public.operator_agents IS
    'The four operator agents'' definitions: job description (the prompt), schedule cron (executed by '
    'n8n), daily draft cap and monthly token ceiling. CoreSwift stores the definition so generate '
    'loads it from one place and the console can show it. Tenant table under the standard '
    'tenant_isolation policy (migrations/298).';
