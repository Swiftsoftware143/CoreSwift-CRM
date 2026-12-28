-- 337_call_list.sql — THE DAILY CALL LIST (kanban t_60fb3c21).
--
-- WHAT THIS IS.
--   One row per CALL the workspace made from the "Call today" screen, with the result the person
--   picked: Reached, Voice mail, No answer, Not interested, or "Call back on a date". It is the ONLY
--   new table the card needs: the list itself is NOT stored — it is read from the rows that already
--   describe each contact (scores, open reply tasks, callbacks, opt-outs), so a result shows on the
--   list the moment it is saved and nothing can go stale between two visits.
--
--   * outcome = 'callback' REQUIRES a date (the CHECK below) — a callback with no date would never
--     come back to the top on the day it is due.
--   * client_ref lets the caller name a press ("this is the result of that call") so a double tap is
--     ONE row, ONE timeline entry and ONE automation stop (rule: same event, one result).
--   * channel records how the call was placed: 'dialer' (the phone's own dialer) or 'respondr'
--     (MissedCall Respondr when the workspace has it connected). CoreSwift never places a call.
--
-- All additive and safe to re-run (IF NOT EXISTS / guarded policy).

CREATE TABLE IF NOT EXISTS public.call_results (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id    uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    user_id       uuid,
    outcome       text NOT NULL CHECK (outcome IN ('reached', 'voicemail', 'no_answer', 'not_interested', 'callback')),
    callback_on   date,
    note          text,
    channel       text NOT NULL DEFAULT 'dialer' CHECK (channel IN ('dialer', 'respondr')),
    reason_code   text,
    client_ref    text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT call_results_callback_needs_a_date CHECK (outcome <> 'callback' OR callback_on IS NOT NULL)
);

ALTER TABLE public.call_results ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.call_results FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.call_results;
CREATE POLICY tenant_isolation ON public.call_results
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- The list reads ONE contact's latest result; the contact card reads that contact's history.
CREATE INDEX IF NOT EXISTS idx_call_results_contact_latest
    ON public.call_results (tenant_id, contact_id, created_at DESC);

-- A repeated press that names the same client_ref is ONE result.
CREATE UNIQUE INDEX IF NOT EXISTS uq_call_results_client_ref
    ON public.call_results (tenant_id, client_ref) WHERE client_ref IS NOT NULL;
