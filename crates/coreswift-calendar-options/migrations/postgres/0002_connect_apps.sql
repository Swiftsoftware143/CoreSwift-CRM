-- coreswift-calendar-options: connect-your-own-app (API keys, webhooks, iCal feeds).

CREATE TABLE IF NOT EXISTS cal_api_keys (
    id           UUID PRIMARY KEY,
    tenant_id    TEXT NOT NULL,
    name         TEXT NOT NULL,
    prefix       TEXT NOT NULL,
    key_hash     TEXT NOT NULL UNIQUE,   -- SHA-256 of the key; the key itself is never stored
    scopes       TEXT[] NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL,
    last_used_at TIMESTAMPTZ,
    revoked_at   TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS cal_api_keys_tenant ON cal_api_keys (tenant_id);

CREATE TABLE IF NOT EXISTS cal_webhooks (
    id         UUID PRIMARY KEY,
    tenant_id  TEXT NOT NULL,
    url        TEXT NOT NULL,
    secret     TEXT NOT NULL,            -- signing secret, needed to sign each delivery
    events     TEXT[] NOT NULL,
    active     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS cal_webhooks_tenant ON cal_webhooks (tenant_id);

-- Delivery log. Kept after a webhook is deleted so the owner can still see what went out.
CREATE TABLE IF NOT EXISTS cal_webhook_deliveries (
    id              UUID PRIMARY KEY,
    endpoint_id     UUID NOT NULL,
    tenant_id       TEXT NOT NULL,
    event_id        UUID NOT NULL,
    event_type      TEXT NOT NULL,
    payload         JSONB NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pending', 'delivered', 'dead')),
    attempts        INT NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    last_status     INT,
    last_error      TEXT,
    created_at      TIMESTAMPTZ NOT NULL,
    delivered_at    TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS cal_webhook_deliveries_due ON cal_webhook_deliveries (next_attempt_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS cal_webhook_deliveries_endpoint ON cal_webhook_deliveries (endpoint_id, created_at DESC);

CREATE TABLE IF NOT EXISTS cal_feed_tokens (
    id         UUID PRIMARY KEY,
    tenant_id  TEXT NOT NULL,
    target     JSONB NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS cal_feed_tokens_tenant ON cal_feed_tokens (tenant_id);
