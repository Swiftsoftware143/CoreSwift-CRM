-- Audit gaps 2.11 and 2.12: who else is on a conversation, skills-based routing, parent and child
-- tickets, one-click scenarios. Same tenant isolation as every other tenant table.

-- 2.11 Presence. Short-lived: a row older than the window in src/presence/mod.rs is ignored and swept.
CREATE TABLE IF NOT EXISTS public.conversation_presence (
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('ticket', 'message')),
    item_id      uuid NOT NULL,
    user_id      uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    seen_at      timestamptz NOT NULL DEFAULT now(),
    typing_until timestamptz,
    PRIMARY KEY (tenant_id, kind, item_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_conversation_presence_seen ON public.conversation_presence (seen_at);
ALTER TABLE public.conversation_presence ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.conversation_presence FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.conversation_presence;
CREATE POLICY tenant_isolation ON public.conversation_presence
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- 2.12 Parent and child tickets, and the two facts routing reads.
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS parent_id uuid REFERENCES public.tickets(id) ON DELETE SET NULL;
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS category text;
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS language text;
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS routed_at timestamptz;
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS routed_by text;
ALTER TABLE public.tickets DROP CONSTRAINT IF EXISTS tickets_not_own_parent;
ALTER TABLE public.tickets ADD CONSTRAINT tickets_not_own_parent CHECK (parent_id IS NULL OR parent_id <> id);
CREATE INDEX IF NOT EXISTS idx_tickets_parent ON public.tickets (parent_id) WHERE parent_id IS NOT NULL;
-- Tickets that exist today are never routed after the fact.
UPDATE public.tickets SET routed_at = now(), routed_by = 'before routing' WHERE routed_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_tickets_unrouted ON public.tickets (created_at) WHERE routed_at IS NULL;

CREATE TABLE IF NOT EXISTS public.helpdesk_agents (
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    skills          text[] NOT NULL DEFAULT '{}',
    takes_tickets   boolean NOT NULL DEFAULT true,
    max_open        integer CHECK (max_open IS NULL OR max_open > 0),
    last_routed_at  timestamptz,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id)
);
ALTER TABLE public.helpdesk_agents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.helpdesk_agents FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.helpdesk_agents;
CREATE POLICY tenant_isolation ON public.helpdesk_agents
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.helpdesk_routing_rules (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    position    integer NOT NULL DEFAULT 0,
    is_active   boolean NOT NULL DEFAULT true,
    categories  text[] NOT NULL DEFAULT '{}',
    languages   text[] NOT NULL DEFAULT '{}',
    channels    text[] NOT NULL DEFAULT '{}',
    keywords    text[] NOT NULL DEFAULT '{}',
    skill       text NOT NULL,
    queue_id    uuid REFERENCES public.helpdesk_queues(id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_helpdesk_routing_rules_tenant ON public.helpdesk_routing_rules (tenant_id, position);
ALTER TABLE public.helpdesk_routing_rules ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.helpdesk_routing_rules FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.helpdesk_routing_rules;
CREATE POLICY tenant_isolation ON public.helpdesk_routing_rules
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.helpdesk_routing_settings (
    tenant_id         uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    enabled           boolean NOT NULL DEFAULT true,
    fallback_queue_id uuid REFERENCES public.helpdesk_queues(id) ON DELETE SET NULL,
    updated_at        timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE public.helpdesk_routing_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.helpdesk_routing_settings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.helpdesk_routing_settings;
CREATE POLICY tenant_isolation ON public.helpdesk_routing_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.ticket_scenarios (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    description text NOT NULL DEFAULT '',
    actions     jsonb NOT NULL DEFAULT '[]'::jsonb,
    position    integer NOT NULL DEFAULT 0,
    use_count   integer NOT NULL DEFAULT 0,
    created_by  uuid REFERENCES public.users(id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);
ALTER TABLE public.ticket_scenarios ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.ticket_scenarios FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.ticket_scenarios;
CREATE POLICY tenant_isolation ON public.ticket_scenarios
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
