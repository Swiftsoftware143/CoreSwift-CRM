-- 242 — ACCOUNT-LEVEL ANTI-SPAM RULES (kanban t_c38041bf, David 2026-12-01)
--
-- Measured before this file: the provider layer already refused machine mail a contact row and
-- already FILED a message the provider scored as spam (`folder='spam'`, no contact, no ticket,
-- no auto-reply), and the inbox has a real Spam folder with an "empty Spam" action. What did not
-- exist was any per-account rule: `information_schema` carried no spam/block/allow table and no
-- route or screen could set one, so a customer could neither block a sender who kept getting
-- through nor rescue a good sender the provider scored as spam.
--
-- ONE row per rule, per account. `kind` decides the arm; `value` is a lowercased, trimmed sender
-- address or bare domain, normalised by the trigger at the LAST point every write passes, so a
-- handler that forgets to normalise cannot store a rule that never matches.
--
-- Precedence lives in code (`private_email::spam_rules::evaluate`, called once per delivery):
-- allow_sender / allow_domain beat the provider's spam verdict AND any block rule; then
-- block_sender / block_domain file the message into Spam exactly as the provider-spam arm does.
--
-- Idempotent on purpose: applied on boot by the sqlx ledger, or by hand, the state is the same.

CREATE TABLE IF NOT EXISTS private_email_spam_rules (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind        text NOT NULL CHECK (kind IN ('block_sender', 'block_domain', 'allow_sender', 'allow_domain')),
    value       text NOT NULL CHECK (btrim(value) <> ''),
    note        text,
    is_active   boolean NOT NULL DEFAULT true,
    created_by  uuid,
    created_at  timestamptz NOT NULL DEFAULT NOW(),
    updated_at  timestamptz NOT NULL DEFAULT NOW(),
    UNIQUE (tenant_id, kind, value)
);

-- The evaluation query filters on the account and only reads live rules.
CREATE INDEX IF NOT EXISTS idx_private_email_spam_rules_tenant_active
    ON private_email_spam_rules (tenant_id, is_active);

-- Normalise at the last point every write passes: a rule typed as "Bob@Example.COM " is stored as
-- `bob@example.com`, so the inbound comparison (also lowercased) can match it. An empty value is
-- refused here rather than becoming a rule that looks real and matches nothing.
CREATE OR REPLACE FUNCTION private_email_spam_rules_normalise() RETURNS trigger AS $$
BEGIN
    NEW.value := lower(btrim(NEW.value));
    IF NEW.value = '' THEN
        RAISE EXCEPTION 'a spam rule needs a sender address or a domain';
    END IF;
    NEW.updated_at := NOW();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_private_email_spam_rules_normalise ON private_email_spam_rules;
CREATE TRIGGER trg_private_email_spam_rules_normalise
    BEFORE INSERT OR UPDATE ON private_email_spam_rules
    FOR EACH ROW EXECUTE FUNCTION private_email_spam_rules_normalise();
