-- CARD 19 (kanban t_1064fdee) — THE PRIVATE AD-UPLOAD LINK AND THE FILES IT TAKES.
--
-- A sponsor gets ONE private link per booking, made of a long random code. It opens only that
-- order, works without a login, and can be turned off. The files live in the DATABASE (the same
-- decision `image_store` and the media library already made: this container binds only its release
-- binary and migrations/, so a file written at run time dies with the next restart and no host
-- webroot could serve it). Nothing here is public: the bytes are served only through the token door.
--
-- Additive and reversible: drop the table, drop the column.
ALTER TABLE booking_orders ADD COLUMN IF NOT EXISTS ad_form_token text;
CREATE UNIQUE INDEX IF NOT EXISTS uq_booking_orders_ad_token
    ON booking_orders (ad_form_token) WHERE ad_form_token IS NOT NULL;

CREATE TABLE IF NOT EXISTS booking_ad_files (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid        NOT NULL,
    order_id     uuid        NOT NULL,
    filename     text        NOT NULL,
    content_type text        NOT NULL,
    bytes        bigint      NOT NULL,
    data         bytea       NOT NULL,
    uploaded_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS booking_ad_files_order_idx ON booking_ad_files (order_id);
CREATE INDEX IF NOT EXISTS booking_ad_files_tenant_idx ON booking_ad_files (tenant_id);
