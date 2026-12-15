-- 302_available_providers_category_signup.sql — the Integration Center is a DATA-BACKED catalogue
-- grid (David fleet rule, 2026-12-15, bus seq 6083).
--
-- The catalogue rows already carried name/description/icon/requirements, but nothing said which
-- CATEGORY a connector belongs to or where a customer SIGNS UP for the provider — so the console
-- could only print one flat wall of cards, and "sign up at …" was a hardcoded array in a SPA.
-- Both are now columns on the catalogue itself: a connector added to `available_providers` later
-- appears under its own category and carries its own sign-up link with no code change.
--
-- `coming_soon = false` remains the authoritative "this app can actually use it" flag (the API
-- already refuses a flagged provider on POST /provider-keys); the console hides coming-soon rows.
SET app.service = 'on';

ALTER TABLE available_providers ADD COLUMN IF NOT EXISTS category VARCHAR(64) NOT NULL DEFAULT 'Other';
ALTER TABLE available_providers ADD COLUMN IF NOT EXISTS signup_url TEXT;

COMMENT ON COLUMN available_providers.category IS
    'Integration Center group on the catalogue grid (Lead Capture, Payments, Email, SMS & Voice, AI, Calendar, Loyalty & Rewards, ...). Plain words, shown as the card badge and the filter chip.';
COMMENT ON COLUMN available_providers.signup_url IS
    'Where a customer signs up for this provider, shown on the card as "Sign up at …". NULL = no public sign-up (a first-party CoreSwift app, or the operator already holds the account).';

UPDATE available_providers SET category = CASE key
    WHEN 'adaswift'             THEN 'Lead Capture'
    WHEN 'funnelswift'          THEN 'Lead Capture'
    WHEN 'missedcall-responder' THEN 'Lead Capture'
    WHEN 'multi-directory'      THEN 'Lead Capture'
    WHEN 'workflowswift'        THEN 'Lead Capture'
    WHEN 'incentiveswift'       THEN 'Loyalty & Rewards'
    WHEN 'epi'                  THEN 'Payments'
    WHEN 'nmi'                  THEN 'Payments'
    WHEN 'paypal'               THEN 'Payments'
    WHEN 'stripe'               THEN 'Payments'
    WHEN 'mailgun'              THEN 'Email'
    WHEN 'letterman'            THEN 'Email'
    WHEN 'sendgrid'             THEN 'Email'
    WHEN 'sendiio'              THEN 'Email'
    WHEN 'telnyx'               THEN 'SMS & Voice'
    WHEN 'deepseek'             THEN 'AI'
    WHEN 'openai'               THEN 'AI'
    WHEN 'nexweave'             THEN 'AI'
    WHEN 'google_calendar'      THEN 'Calendar'
    WHEN 'sam_gov'              THEN 'Government Data'
    WHEN 'usaspending'          THEN 'Government Data'
    ELSE category
END
WHERE key IN ('adaswift','funnelswift','missedcall-responder','multi-directory','workflowswift',
              'incentiveswift','epi','nmi','paypal','stripe','mailgun','letterman','sendgrid',
              'sendiio','telnyx','deepseek','openai','nexweave','google_calendar','sam_gov','usaspending');

UPDATE available_providers SET signup_url = CASE key
    WHEN 'stripe'          THEN 'https://dashboard.stripe.com/register'
    WHEN 'paypal'          THEN 'https://www.paypal.com/us/business/open-business-account'
    WHEN 'nmi'             THEN 'https://www.nmi.com/'
    WHEN 'epi'             THEN 'https://www.electronicpayments.com/'
    WHEN 'telnyx'          THEN 'https://telnyx.com/sign-up'
    WHEN 'mailgun'         THEN 'https://signup.mailgun.com/new/signup'
    WHEN 'openai'          THEN 'https://platform.openai.com/signup'
    WHEN 'deepseek'        THEN 'https://platform.deepseek.com/'
    WHEN 'google_calendar' THEN 'https://console.cloud.google.com/'
    ELSE signup_url
END
WHERE key IN ('stripe','paypal','nmi','epi','telnyx','mailgun','openai','deepseek','google_calendar');
