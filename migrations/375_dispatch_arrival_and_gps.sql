-- 375_dispatch_arrival_and_gps.sql — arrival windows and the on-site GPS check (kanban t_e5e36ed6).
--
-- GATE 2 (the on-site check): when a subcontractor presses "started on site" the browser sends its
-- GPS. If the job's location carries coordinates and the start point is further than the account's
-- own tolerance from them (default 0.2 miles, `tenants.settings -> dispatch -> gps_tolerance_miles`)
-- the start is ACCEPTED but FLAGGED, with the measured distance kept on the job so the owner's board
-- can show it and the payout decision has the evidence.
--
-- ARRIVAL WINDOWS: the two-hour (or any) window the customer was promised. A job that is still not
-- on site 15 minutes after the window closes is a job the owner needs to see — the board paints it
-- red (`arrival_overdue`, computed in one place like `acceptance_overdue`).
--
-- Additive and idempotent.

ALTER TABLE public.dispatch_jobs
    ADD COLUMN IF NOT EXISTS window_start      timestamptz,
    ADD COLUMN IF NOT EXISTS window_end        timestamptz,
    ADD COLUMN IF NOT EXISTS start_gps_miles   numeric(8, 3),
    ADD COLUMN IF NOT EXISTS start_gps_flagged boolean NOT NULL DEFAULT false;

-- The board asks "which jobs are past their arrival window and still not on site?" — a partial
-- index keeps that read off the table scan.
CREATE INDEX IF NOT EXISTS dispatch_jobs_arrival_idx
    ON public.dispatch_jobs (tenant_id, window_end)
    WHERE status IN ('assigned', 'accepted', 'en_route');
