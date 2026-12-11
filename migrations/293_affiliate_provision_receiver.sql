-- 293_affiliate_provision_receiver.sql — the affiliate provisioning receiver (kanban t_080ad5a1).
--
-- The target-side half of the affiliate blueprint: POST /api/internal/provision creates (or
-- attributes) a free account for a customer a partner referred. Contract:
-- /opt/swift/docs/affiliate-target-side-contract-20261211.md §"Behaviour".
--
-- ATTRIBUTION LIVES ON THE ACCOUNT (the tenant row), write-once — never on a user row. One email is
-- one account here and an account has several users, so a per-user column would lose the attribution
-- the moment a teammate is invited. "Write-once" is enforced by every writer passing the same
-- `WHERE referred_by_affiliate_id IS NULL` guard; first touch wins and is never overwritten.
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS referred_by_affiliate_id uuid;

-- The checkout reads it per charge; a partial index keeps that lookup off a full scan as the table
-- grows. Only attributed accounts are indexed.
CREATE INDEX IF NOT EXISTS idx_tenants_referred_by_affiliate
    ON tenants (referred_by_affiliate_id)
    WHERE referred_by_affiliate_id IS NOT NULL;

-- IDEMPOTENCY: the flagship retries an outbox event after a timeout, so the SAME event id must never
-- mint a second account. The primary key IS the guard: an insert that conflicts means "already done".
CREATE TABLE IF NOT EXISTS processed_provisioning_events (
    event_id    text PRIMARY KEY,
    app         text NOT NULL,
    status      text NOT NULL,
    email       text,
    tenant_id   uuid,
    created_at  timestamptz NOT NULL DEFAULT now()
);

-- THE SINGLE-USE SETUP TOKEN: `password_resets` already backs the reset/claim flow and carries a
-- `used` boolean. The contract asks for a `used_at` stamp so "when was this consumed" is a fact
-- rather than an inference; added here (it did not exist), and the reset handler now stamps it in
-- the same statement that marks the token used.
ALTER TABLE password_resets ADD COLUMN IF NOT EXISTS used_at timestamptz;
