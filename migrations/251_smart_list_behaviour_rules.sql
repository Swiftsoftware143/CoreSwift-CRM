-- 251_smart_list_behaviour_rules.sql
--
-- SMART LISTS THAT SELECT ON BEHAVIOUR, NOT ONLY TAGS (kanban t_d88caea0).
--
-- The list engine gained five rule fields that ask what a contact DID: `email_opened`,
-- `link_clicked`, `email_replied`, `booking_attended`, `last_activity`. Each one reads evidence the
-- product already records; nothing new is stored and no column changes shape.
--
-- Additive only: indexes, no DDL on any table.
--
-- WHY THE INDEXES. These rules run on EVERY dynamic-list refresh, and a refresh now fires from the
-- provider webhook, the tracked-link click door, the inbound mail receiver and a confirmed booking —
-- i.e. on the hot path of ordinary traffic. Without the indexes each evaluation is a sequential scan
-- of the account's whole event ledger, which turns a busy account's open into a slow request. The
-- leading column is always (tenant_id, …) because every query is tenant-scoped first: a cross-tenant
-- index would let one account's evaluation cost be paid by another's rows.
--
-- All of these are expression indexes on lower(address) / lower(from_address) because contact
-- matching is case-insensitive; an index on the raw column would not be used by `lower(x) = lower($n)`.

-- Opens and clicks are matched to a contact by address, within a window.
CREATE INDEX IF NOT EXISTS idx_email_events_tenant_addr_event
    ON email_events (tenant_id, lower(address), event, occurred_at DESC);

-- Replies and general inbound activity are matched to a contact by its own address.
CREATE INDEX IF NOT EXISTS idx_private_email_messages_from_received
    ON private_email_messages (tenant_id, lower(from_address), received_at DESC);

-- A booking can name its contact directly or only carry the address the customer typed.
CREATE INDEX IF NOT EXISTS idx_booking_orders_tenant_customer_email
    ON booking_orders (tenant_id, lower(customer_email));

-- "Attended" = a confirmed booking whose start time has passed, so the window scan is by start time.
CREATE INDEX IF NOT EXISTS idx_booking_bookings_status_starts
    ON booking_bookings (status, starts_at DESC);

-- Last-activity reads the contact's own last-contact stamp inside a window.
CREATE INDEX IF NOT EXISTS idx_contacts_tenant_last_contacted
    ON contacts (tenant_id, last_contacted_at DESC);

COMMENT ON INDEX idx_email_events_tenant_addr_event IS
    'Behaviour list rules: "opened/clicked an email in the last N days" (t_d88caea0).';
COMMENT ON INDEX idx_private_email_messages_from_received IS
    'Behaviour list rules: "replied in the last N days" (t_d88caea0).';
COMMENT ON INDEX idx_booking_bookings_status_starts IS
    'Behaviour list rules: "attended a booking in the last N days" (t_d88caea0).';
