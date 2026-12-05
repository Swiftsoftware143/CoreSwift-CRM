-- 263_tenant_brand_style.sql — the booking page's STYLE SYSTEM (kanban t_76e3d6e4, David 2026-12-05).
--
-- A tenant chooses ONE colour (tenants.primary_color) and a scheme model; the page generates the
-- monochromatic/analogous ramp, the gradient and the optional low-contrast texture from it. This
-- column holds only those three generation choices as a small validated document:
--
--   {"scheme": "monochromatic" | "analogous", "gradient": true|false,
--    "pattern": "none"|"dots"|"grid"|"diagonal"}
--
-- The colour itself stays in the existing `tenants.primary_color` / `tenants.accent_color` columns
-- (the ONE branding store), and a per-calendar override stays in `booking_calendars.settings.theme`
-- — no second store, no new table.
ALTER TABLE tenants
    ADD COLUMN IF NOT EXISTS brand_style jsonb NOT NULL DEFAULT '{}'::jsonb;

COMMENT ON COLUMN tenants.brand_style IS
    'Booking style system choices (scheme/gradient/pattern). The base colour is tenants.primary_color.';
