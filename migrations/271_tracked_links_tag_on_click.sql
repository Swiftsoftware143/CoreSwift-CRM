-- 271_tracked_links_tag_on_click.sql — a click can now BE the behaviour (kanban t_8c8bdba2).
--
-- What the box had (measured 2026-12-08): `tracked_links` and `link_clicks` existed with 0 rows.
-- A link could only be created BY HAND on the Tracked Links screen, carried exactly ONE tag, and was
-- recorded via `/track/<slug>?contact_id=<uuid>` — i.e. the recipient had to be identified by a RAW
-- contact id in the URL, nothing rewrote a link inside an email, and no tag was ever applied.
--
-- What this migration adds, so a click inside a real message can carry a tag per recipient:
--   1. `tracked_links.label` / `link_kind` — what the link is called and which suggestion it came
--      from ('interest', 'visited', 'offer', 'custom'). `tag_id` becomes optional: a link can have
--      zero, one or MANY tags now, held in `tracked_link_tags`.
--   2. `target_hash` + a partial unique index on (tenant_id, target_hash): send-time rendering can
--      reuse ONE link row per destination instead of minting a duplicate for every email.
--   3. `tracked_link_tags` — the "on click apply tag(s)" set, one row per tag.
--   4. `link_clicks.outbound_message_id` / `user_agent_hash` / `destination` — which message a click
--      came from (so an email sequence can branch on "clicked"), a privacy-safe UA fingerprint (never
--      the raw agent string), and where it was going.
--
-- Idempotent: safe to re-run (ADD COLUMN IF NOT EXISTS / CREATE … IF NOT EXISTS / guarded backfill).

ALTER TABLE tracked_links ADD COLUMN IF NOT EXISTS label text;
ALTER TABLE tracked_links ADD COLUMN IF NOT EXISTS link_kind text;
ALTER TABLE tracked_links ADD COLUMN IF NOT EXISTS target_hash text;
ALTER TABLE tracked_links ALTER COLUMN tag_id DROP NOT NULL;

-- One link row per destination per workspace. Partial: legacy rows created before this migration have
-- no hash and keep working through their slug.
CREATE UNIQUE INDEX IF NOT EXISTS tracked_links_tenant_target_hash
    ON tracked_links (tenant_id, target_hash) WHERE target_hash IS NOT NULL;

CREATE TABLE IF NOT EXISTS tracked_link_tags (
    tracked_link_id uuid NOT NULL REFERENCES tracked_links(id) ON DELETE CASCADE,
    tag_id          uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    PRIMARY KEY (tracked_link_id, tag_id)
);
CREATE INDEX IF NOT EXISTS tracked_link_tags_tag ON tracked_link_tags (tag_id);

ALTER TABLE link_clicks ADD COLUMN IF NOT EXISTS outbound_message_id uuid
    REFERENCES outbound_messages(id) ON DELETE SET NULL;
ALTER TABLE link_clicks ADD COLUMN IF NOT EXISTS user_agent_hash text;
ALTER TABLE link_clicks ADD COLUMN IF NOT EXISTS destination text;
CREATE INDEX IF NOT EXISTS idx_link_clicks_message ON link_clicks (outbound_message_id);

-- Carry the old single tag into the new set. Nothing to do on an empty table; a workspace that had
-- used the old screen keeps the tag it chose.
INSERT INTO tracked_link_tags (tracked_link_id, tag_id, tenant_id)
SELECT id, tag_id, tenant_id FROM tracked_links WHERE tag_id IS NOT NULL
ON CONFLICT DO NOTHING;
