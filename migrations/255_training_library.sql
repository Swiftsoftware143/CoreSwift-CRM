-- TRAINING LIBRARY (kanban t_e0d1f5d5, David 2026-12-03).
--
-- The product's training videos live in a PRIVATE per-product R2 bucket
-- (`sws-training-coreswift`). Nothing in that bucket has a public URL. The app mints a
-- short-lived pre-signed GET for ONE object, and only after it has proved two things:
-- a live session for this app, and a plan that includes this product's training.
--
-- Three tables, one responsibility each:
--   * `training_videos`    — the catalogue (one row per object; `product` is what pins a row to
--                            THIS app's bucket, so a FunnelSwift video can never be minted here)
--   * `training_progress`  — per-user watch position, so the catalogue can show progress
--   * `training_mint_log`  — one row per SUCCESSFUL mint: who, which object, what IP, when it
--                            expires. A link fetched from twenty addresses is then visible.
--
-- The entitlement is a normal module-registry key (`training`), assigned to the PAID plans and
-- deliberately off `free`, so the admin's Features & Plans panel controls it like every other
-- module and the refusal names the plan that unlocks it.

CREATE TABLE IF NOT EXISTS training_videos (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    product          text NOT NULL,
    slug             text NOT NULL,
    title            text NOT NULL,
    description      text,
    duration_seconds integer NOT NULL DEFAULT 0,
    object_key       text NOT NULL,
    sort_order       integer NOT NULL DEFAULT 0,
    is_published     boolean NOT NULL DEFAULT true,
    created_at       timestamptz NOT NULL DEFAULT now(),
    -- One catalogue entry per course item...
    CONSTRAINT training_videos_product_slug_key UNIQUE (product, slug),
    -- ...and one PRODUCT per object: the same bytes can never be sold as two products' training.
    CONSTRAINT training_videos_product_object_key_key UNIQUE (product, object_key),
    CONSTRAINT training_videos_duration_non_negative CHECK (duration_seconds >= 0)
);

CREATE INDEX IF NOT EXISTS idx_training_videos_product
    ON training_videos (product, is_published, sort_order);

CREATE TABLE IF NOT EXISTS training_progress (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id          uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    video_id         uuid NOT NULL REFERENCES training_videos(id) ON DELETE CASCADE,
    position_seconds integer NOT NULL DEFAULT 0,
    completed        boolean NOT NULL DEFAULT false,
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT training_progress_user_video_key UNIQUE (user_id, video_id),
    CONSTRAINT training_progress_position_non_negative CHECK (position_seconds >= 0)
);

CREATE TABLE IF NOT EXISTS training_mint_log (
    id          bigserial PRIMARY KEY,
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    product     text NOT NULL,
    video_id    uuid NOT NULL,
    object_key  text NOT NULL,
    ip          inet,
    minted_at   timestamptz NOT NULL DEFAULT now(),
    expires_at  timestamptz NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_training_mint_log_user
    ON training_mint_log (user_id, minted_at DESC);

-- The entitlement key. One row in the catalogue; the admin panel renders it from here.
INSERT INTO modules (key, name, description, icon, sort_order, is_active)
SELECT 'training',
       'Training library',
       'The product training videos for this account''s plan.',
       'book-open',
       95,
       true
WHERE NOT EXISTS (SELECT 1 FROM modules WHERE key = 'training');

-- PAID plans include the training library; `free` is explicitly switched OFF (a row with
-- enabled = false, not a missing row, so the admin panel shows the box unticked and the gate
-- and the panel read the same assignment).
INSERT INTO plan_modules (plan_id, module_id, enabled)
SELECT p.id, m.id, (p.slug <> 'free')
  FROM plans p
  JOIN modules m ON m.key = 'training'
 WHERE p.is_active
ON CONFLICT (plan_id, module_id) DO NOTHING;

-- WHAT IS THIS MODULE FOR (the census the admin console reads).
COMMENT ON TABLE training_videos IS
    'Per-product training catalogue. `product` pins every row to ONE app''s private bucket.';
COMMENT ON TABLE training_mint_log IS
    'One row per successful pre-signed training link: user, object, IP, mint time and expiry.';
