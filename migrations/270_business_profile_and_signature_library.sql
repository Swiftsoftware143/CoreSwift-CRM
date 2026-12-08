-- 270_business_profile_and_signature_library.sql — the business record every merge field reads, and a
-- signature LIBRARY (text + logo + PS) assignable per workspace, per broadcast and per automation.
--
-- Why this exists (kanban t_f88afff0, David 2026-12-08): *"signatures must be pre-populated in one
-- place and usable in the inbox, in every automation (a DIFFERENT signature per automation), and in
-- broadcasts … where do merge fields pull from — there must be one place holding business name,
-- address, phone, website, logo."*
--
-- What the box actually had (measured 2026-12-08):
--   * `tenant_email_signatures` — ONE row per workspace, five plain text fields (name, title, company,
--     phone, line). No image, no PS block, no second signature, no per-automation choice;
--   * `business_profiles` — the CRM's DIRECTORY/trial table (unit, current_state, subscription_active,
--     last_activity_at). It is read by the trial monitors and written by the operator webhook actions;
--     it is not an address book for a workspace and must not become one (two readers, two meanings).
--     The business record below is a NEW table so neither reader drifts.
--
-- What this migration adds:
--   1. `tenant_business_profile` — exactly ONE row per workspace: the single source for
--      business.name / legal_name / address / phone / website / support_email / sender name+title /
--      calendar link / review link / socials. The logo is NOT duplicated: it stays in the branding
--      record (`tenants.branding_logo_url`, one logo per workspace, already embedded as an inline
--      MIME part in sent mail). Business Profile shows it and its upload writes that same record.
--   2. `email_signatures` — a named LIBRARY per workspace. Each row is text (`body_html`, merge tokens
--      allowed) + an optional logo + an optional PS block (marketing). `is_default` marks the one the
--      inbox and broadcasts use when nothing more specific is chosen.
--   3. A backfill: every workspace's existing five-field signature becomes its first library row,
--      marked default, so no wording a customer already typed disappears and nothing needs re-typing.
--
-- It is idempotent: re-running changes nothing (CREATE … IF NOT EXISTS, guarded backfill).

-- ── 1. The business profile: ONE record per workspace ───────────────────────────────────────────
CREATE TABLE IF NOT EXISTS tenant_business_profile (
    tenant_id      uuid PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    legal_name     text NOT NULL DEFAULT '',
    trading_name   text NOT NULL DEFAULT '',
    address_line1  text NOT NULL DEFAULT '',
    address_line2  text NOT NULL DEFAULT '',
    city           text NOT NULL DEFAULT '',
    region         text NOT NULL DEFAULT '',
    postal_code    text NOT NULL DEFAULT '',
    country        text NOT NULL DEFAULT '',
    phone          text NOT NULL DEFAULT '',
    website        text NOT NULL DEFAULT '',
    support_email  text NOT NULL DEFAULT '',
    sender_name    text NOT NULL DEFAULT '',
    sender_title   text NOT NULL DEFAULT '',
    calendar_link  text NOT NULL DEFAULT '',
    review_link    text NOT NULL DEFAULT '',
    socials        jsonb NOT NULL DEFAULT '{}'::jsonb,
    updated_at     timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE tenant_business_profile IS
  'The one business record per workspace. Source of every business.* / sender.* merge token used by signatures, emails, broadcasts, automations and AI drafts.';

-- ── 2. The signature library: text + optional logo + optional PS, one default per workspace ─────
CREATE TABLE IF NOT EXISTS email_signatures (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name        varchar(120) NOT NULL,
    body_html   text NOT NULL DEFAULT '',
    ps_text     text NOT NULL DEFAULT '',
    show_logo   boolean NOT NULL DEFAULT true,
    is_default  boolean NOT NULL DEFAULT false,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

-- ONE default per workspace, enforced by the database rather than by a handler that hopes.
CREATE UNIQUE INDEX IF NOT EXISTS email_signatures_one_default_per_tenant
    ON email_signatures (tenant_id) WHERE is_default;

CREATE INDEX IF NOT EXISTS email_signatures_tenant
    ON email_signatures (tenant_id, created_at);

-- ── 3. Backfill: the existing five-field signature becomes the workspace's default library row ──
-- The composer/paths keep working even for a workspace that never opens the new screen. A workspace
-- whose five fields are all blank gets no row (an empty default would print an empty block).
INSERT INTO email_signatures (tenant_id, name, body_html, ps_text, show_logo, is_default)
SELECT s.tenant_id,
       'Workspace default',
       trim(BOTH E'\n' FROM concat_ws(E'\n',
            NULLIF(btrim(s.full_name), ''),
            NULLIF(concat_ws(' · ',
                             NULLIF(btrim(s.job_title), ''),
                             NULLIF(btrim(s.company), '')), ''),
            NULLIF(btrim(s.phone), ''),
            NULLIF(btrim(s.line), '')
       )),
       '',
       true,
       true
  FROM tenant_email_signatures s
 WHERE NOT EXISTS (
        SELECT 1 FROM email_signatures e WHERE e.tenant_id = s.tenant_id
 )
   AND trim(BOTH E'\n' FROM concat_ws(E'\n',
            NULLIF(btrim(s.full_name), ''),
            NULLIF(concat_ws(' · ',
                             NULLIF(btrim(s.job_title), ''),
                             NULLIF(btrim(s.company), '')), ''),
            NULLIF(btrim(s.phone), ''),
            NULLIF(btrim(s.line), '')
       )) <> '';
