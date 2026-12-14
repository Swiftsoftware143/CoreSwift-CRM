-- 301_signup_claim_link.sql — ONE sign-up pattern for every public app (David, 2026-12-14,
-- fleet rule bus seq 5597).
--
-- Sign-up never sets a password on the spot and never mails one. Every door that mints an account
-- creates it with an unknowable placeholder hash and leaves `users.password_set_at` NULL until the
-- customer spends the single-use "set your password" link (which the existing reset-password
-- handler stamps in the same statement that writes their chosen password).
--
-- Existing accounts keep working exactly as before: their password was already minted AND emailed
-- in the old model, so they are back-filled to "has a password". Only accounts created from now
-- on start NULL.
SET app.service = 'on';

ALTER TABLE users ADD COLUMN IF NOT EXISTS password_set_at timestamptz;

COMMENT ON COLUMN users.password_set_at IS
    'When the account holder first chose/knew a password. NULL = a fresh account that has never '
    'used its single-use set-password link: it cannot sign in (login answers "has not chosen a '
    'password yet") until the link is spent. Stamped by reset-password, initial-password, '
    'change-password and the operator force-password arm.';

UPDATE users
   SET password_set_at = COALESCE(password_changed_at, created_at, NOW())
 WHERE password_set_at IS NULL;

-- The shipped default templates must not carry a password placeholder any more: the signup /
-- invite / provisioning mail is the one-time LINK mail (`account_claim`). Rewrite the two default
-- rows that printed "Password: {{password}}" so no screen in the operator's Email Templates panel
-- promises a mailed password.
UPDATE email_templates
   SET body = E'Welcome to {{app_name}}, {{name}}!\n\nYour account has been created. There is no password yet — choose one with this single-use link:\n\n{{link}}\n\nThe link works once and expires in 7 days.\n\nEmail: {{email}}\nLogin: {{app_url}}/login\n\nBest,\nThe {{app_name}} Team',
       html_body = '<h2>Welcome to {{app_name}}, {{name}}!</h2><p>Your account has been created. There is no password yet — choose one with this single-use link:</p><p><a href="{{link}}">Choose your password</a> (works once, expires in 7 days)</p><p>Email: {{email}}<br><a href="{{app_url}}/login">Log in here</a></p><p>Best,<br>The {{app_name}} Team</p>',
       updated_at = now()
 WHERE template_type = 'welcome'
   AND is_default = true
   AND tenant_id IS NULL
   AND (COALESCE(body, body_text, '') LIKE '%{{password}}%'
        OR COALESCE(html_body, '') LIKE '%{{password}}%');

UPDATE email_templates
   SET subject = 'Your {{app_name}} account is ready — choose your password',
       body = E'Welcome to {{app_name}}, {{name}}!\n\nYour portfolio account is ready. There is no password yet — choose one with this single-use link:\n\n{{link}}\n\nThe link works once and expires in 7 days (if you already set a password, sign in or use Forgot password instead).\n\nEmail: {{email}}\nAPI key: {{key_prefix}}…\nThe full key is in your account under Settings → API keys. The prefix above is only so you can tell which key this is; it is never the whole key and never enough to use.\n\nSign in: {{app_url}}/login\n\nBest,\nThe {{app_name}} Team',
       html_body = NULL,
       updated_at = now()
 WHERE template_type = 'portfolio_welcome'
   AND is_default = true
   AND tenant_id IS NULL
   AND (COALESCE(body, body_text, '') LIKE '%{{password}}%'
        OR COALESCE(html_body, '') LIKE '%{{password}}%');
