-- THE INVITE ARRIVES BRANDED, NOT AS PLAIN TEXT (kanban t_43877c1d).
--
-- The client portal's sign-in mail was seeded (migration 233) with a TEXT body only, and
-- `email::apply_branding` adds the branded header — the tenant's logo and accent-colour rule — ONLY
-- when the template carries an HTML body (`is_html` is DERIVED from `html_body IS NOT NULL`).
-- Measured on a scratch tenant: the queued message for `client_portal_link` had `is_html = false`, so
-- the first message a client ever receives from the business went out as bare text with no logo.
--
-- The workspace's OWN `html_body` is never touched (a workspace that wrote its own wording keeps it);
-- only the DEFAULT row, and only while it has none. Applying this twice changes nothing.

UPDATE email_templates
   SET html_body = E'<p>Hello,</p>\n'
        || E'<p>Use this link to open your client portal — your projects, your files and your messages with us. It works once and expires in 30 minutes:</p>\n'
        || E'<p><a href="{{link}}">Open my client portal</a></p>\n'
        || E'<p>If you did not ask for this, you can ignore this message.</p>',
       updated_at = now()
 WHERE template_type = 'client_portal_link'
   AND is_default
   AND html_body IS NULL;
