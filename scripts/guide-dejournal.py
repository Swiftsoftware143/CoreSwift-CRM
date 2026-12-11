#!/usr/bin/env python3
"""guide-dejournal.py — turn the customer/admin guides back into operating manuals.

DAVID'S RULE (via CEO, 2026-12-10/11): a guide teaches a person how to USE the app. It does not
document endpoints, migrations, flags or code. Those belong in the generated API reference page.

WHAT THIS DOES, and what it refuses to do:
  * Every <pre> block that is really an API transcript (it contains "/api/" or "curl ") is replaced by
    ONE plain-English sentence naming the screen and what to do there, ending with a pointer to the API
    reference for programmatic access. The sentence is derived from the nearest preceding heading, so
    the replacement keeps the reader's context instead of dumping a generic line.
  * Inline <code>/api/…</code> mentions are replaced by the same screen reference.
  * Nothing else is touched: prose, tables, screenshots and <pre> blocks that are NOT API transcripts
    (a UI walkthrough, a sample email body) are left exactly as they are.

DRY RUN FIRST. `--apply` rewrites the file after writing a timestamped backup next to it, and prints a
per-block report so every removal is reviewable rather than silent. The report is the receipt: a guide
that simply got shorter with no record would be the same class of dishonesty as a 200 that saved nothing.

Usage:
    python3 scripts/guide-dejournal.py public/guide.html            # report only
    python3 scripts/guide-dejournal.py public/guide.html --apply
"""
import html
import re
import sys
import time

API_REF = '/api-reference.html'  # the self-hosted reference page (CEO card t_08235e4a)


def screen_for(heading: str) -> str:
    """A heading is already the reader's word for the screen; strip trailing punctuation only."""
    h = re.sub(r'\s+', ' ', heading).strip().rstrip(':').strip()
    return h or 'the relevant screen'


def task_sentence(heading: str, block: str) -> str:
    """One sentence that tells the reader where to do it on screen."""
    screen = screen_for(heading)
    low = block.lower()
    if 'authorization' in low or 'bearer' in low or 'curl' in low:
        access = 'Sign in and use'
    elif 'response' in low or 'json' in low:
        access = 'These values are shown in'
    else:
        access = 'Do this in'
    return (
        f"<p class=\"config-desc\">{access} <strong>{html.escape(screen)}</strong>. "
        f"Sending or reading the same data programmatically is documented in the "
        f"<a href=\"{API_REF}\">API reference</a>, which is generated from the live app.</p>"
    )


def main() -> int:
    if len(sys.argv) < 2:
        print('usage: guide-dejournal.py <file.html> [--apply]', file=sys.stderr)
        return 2
    path = sys.argv[1]
    apply_ = '--apply' in sys.argv[2:]

    src = open(path, encoding='utf-8').read()
    original_len = len(src)

    # Tokenise into a stream so the "nearest preceding heading" is the one the reader actually sees.
    token = re.compile(r'(<h[1-4][^>]*>[\s\S]*?</h[1-4]>)|(<pre[\s\S]*?</pre>)|(<code>[\s\S]{0,300}?</code>)', re.I)
    heading = ''
    out = []
    replaced_blocks = 0
    replaced_inline = 0
    kept_pre = 0
    report = []
    pos = 0

    for m in token.finditer(src):
        out.append(src[pos:m.start()])
        pos = m.end()
        text = m.group(0)
        if text.lower().startswith(('<h1', '<h2', '<h3', '<h4')):
            heading = re.sub(r'<[^>]+>', '', text)
            out.append(text)
            continue
        if text.lower().startswith('<pre'):
            if '/api/' in text or 'curl ' in text:
                out.append(task_sentence(heading, text))
                replaced_blocks += 1
                report.append(f"  pre  [{screen_for(heading)}] {len(text)} bytes -> one screen sentence")
            else:
                kept_pre += 1
                out.append(text)
            continue
        # inline <code>
        if '/api/' in text:
            out.append(f'<code>{html.escape(screen_for(heading))}</code>')
            replaced_inline += 1
        else:
            out.append(text)
    out.append(src[pos:])
    new = ''.join(out)

    # Two prose shapes survive the token pass: a version badge that reads "API /api/" and a sentence that
    # says "All endpoints sit under /api/". Both are documentation of the transport, not of a task, so they
    # become a pointer instead of a path.
    new = new.replace('v0.1.0 &middot; API /api/', 'v0.1.0 &middot; operator and API access')
    new = new.replace(
        '<p>All endpoints sit under <code>/api/</code>:</p>',
        f'<p>Programmatic access is documented in the <a href="{API_REF}">API reference</a>:</p>',
    )

    # Any /api/ path left anywhere in prose or attributes is a miss: name it rather than hide it.
    leftovers = sorted(set(re.findall(r'/api/[a-z0-9/_:{}.<>-]*', new)))
    leftovers = [p for p in leftovers if p not in (API_REF,)]

    print(f'{path}: {original_len} -> {len(new)} bytes')
    print(f'  API transcript blocks replaced: {replaced_blocks}')
    print(f'  non-API <pre> blocks kept:      {kept_pre}')
    print(f'  inline /api/ mentions replaced: {replaced_inline}')
    print(f'  remaining /api/ mentions:       {len(leftovers)}')
    for r in report[:12]:
        print(r)
    if len(report) > 12:
        print(f'  ...and {len(report) - 12} more')
    if leftovers:
        for p in leftovers[:15]:
            print(f'  LEFT: {p}')

    if not apply_:
        print('  DRY RUN — nothing written. Re-run with --apply.')
        return 0

    backup = f'{path}.bak-{time.strftime("%Y%m%d-%H%M%S")}'
    open(backup, 'w', encoding='utf-8').write(src)
    open(path, 'w', encoding='utf-8').write(new)
    print(f'  APPLIED. backup: {backup}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
