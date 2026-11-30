-- THE CLIENTS / PORTAL SCREEN (kanban t_43877c1d) — invite, resend, revoke, copy the sign-in link.
--
-- Three things the existing surface could not do, all of them storage:
--
--   1. `revoked_at` on `portal_login_tokens`. RESEND has to invalidate the previous link and REVOKE
--      has to kill the outstanding one. Deleting the row would lose the evidence that a link was
--      ever issued, and setting `used_at` would claim the client signed in when they did not. A
--      third state is what the truth needs.
--
--   2. `portal_access_revocations`. Exchanging a one-time link mints a grant: an HMAC over the
--      tenant and the address, with NO expiry and no way to withdraw it. So REVOKE could kill the
--      unsent link and still leave a client who was already signed in with working access for as
--      long as they kept the tab. Each grant now carries the instant it was minted INSIDE the
--      signed string, and a revocation row newer than that instant refuses it on the next request.
--      One row per revoke (not one per address) so the trail says who ended access and when.
--
--   3. The two indexes the console's reads need: "the live link for this address" and "the portal
--      trail for this workspace". The audit trail itself lives in `audit_logs` (the app's ONE
--      audit writer) with `entity_type = 'contact'` and an action named `portal.*`, so an operator
--      answering "did we send it?" reads the same table every other change is recorded in.

ALTER TABLE portal_login_tokens ADD COLUMN IF NOT EXISTS revoked_at timestamptz;

-- The state of one client is read on every paint of the screen: the newest token for an address.
CREATE INDEX IF NOT EXISTS idx_portal_login_tokens_live
    ON portal_login_tokens (tenant_id, lower(address))
    WHERE used_at IS NULL AND revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS portal_access_revocations (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- The address whose live sessions this revocation ends. Lower-case, the same normalisation the
    -- sign-in path and the grant use.
    address       text NOT NULL,
    revoked_at    timestamptz NOT NULL DEFAULT now(),
    -- Who pressed it. SET NULL, not CASCADE: closing an operator's account must not erase the fact
    -- that a client's access was withdrawn.
    actor_user_id uuid REFERENCES users(id) ON DELETE SET NULL,
    actor_email   text
);

CREATE INDEX IF NOT EXISTS idx_portal_access_revocations_addr
    ON portal_access_revocations (tenant_id, lower(address), revoked_at DESC);
