# Inbox plan page — operator notes (repo only, never published)

These notes used to sit in an HTML comment inside `public/inbox.html`, which meant anyone
viewing the page source on coreswiftcrm.com could read internal table names and the server
path to the activation script. The publisher skips `*.md` (see `PAIRS` in
`/opt/swift/scripts/deploy-coreswift-app.sh`), so this file stays in the repo and never ships.

## The offer is the live plan row

`public/inbox.html` does not carry a copy of the price or the limits. The page prints what
`GET /api/v1/public/plans` returns for the `inbox` plan, so it cannot advertise a tier the
software does not enforce. What the row held when the page was written (2026-11-12):

    select slug, price_monthly, price_yearly, is_active from plans where slug = 'inbox';
      inbox | 1.00 | 10.00 | f          <- is_active FALSE on purpose

    plan_modules          -> inbox : private_email only (no CRM module granted)
    plan_module_features  -> inbox : email_mailboxes = 1, email_domains = 1,
                                    email_storage_mb = 5120 (5 GB), email_sending = on,
                                    email_history_days = NULL

## Why the page says card payments are not open yet

No paid plan on this install can take money (no payment processor is connected), so the page
sells the one door that works today — the 30-day free mailbox — and says plainly that the $1
charge opens later. It never invents a payment link. The availability paragraph is the
element marked `data-inbox-availability`.

## When checkout is proven

1. Paste the Inbox plan's working payment destination into Plans & Billing and prove it opens.
2. Run `/opt/swift/bin/cs-inbox-plan.sh activate` — it refuses while the link is missing or
   dead, and flips `is_active` in one update when it opens.
3. Replace the availability paragraph in `public/inbox.html` so the page matches the row.
   `cs-inbox-plan.sh check` names this page and its availability sentence, so the two cannot
   silently disagree.
