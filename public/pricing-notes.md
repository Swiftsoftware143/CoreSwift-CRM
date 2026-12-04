# Pricing page — operator notes (repo only, never published)

The comment these notes came from used to ship inside `public/pricing.html`, exposing table
and column names on the public page, and it still said "sales pages carry NO prices" — untrue
since 2026-11-30, when each tier card began printing the price from the live plan record.
The publisher skips `*.md`, so this stays in the repo.

## Where the numbers come from

`public/pricing.html` prints nothing hardcoded. Each tier card is filled by JavaScript from
`GET /api/v1/public/plans`: the price line from `price_monthly` / `price_yearly`, and each
bound bullet (seats, contacts, pipelines, integrations, storage, API calls, AI) from the
plan's `limits`. A bullet whose live value is empty or zero is hidden rather than printed as
"0". With JavaScript off, the static bullet text is the fallback.

The upsell aside ("Only need one inbox?") links to `/inbox`, which is a real page.

## Re-check after any plan edit

    select slug, name, price_monthly, price_yearly, is_active, sort_order
      from plans order by sort_order;

Only active plans appear to the public (the Inbox and one retired tier are deliberately off
sale). If a tier is added or renamed, add or rename the matching `<article class="tier"
data-plan="<slug>">` block — a card whose slug has no row renders no price line.
