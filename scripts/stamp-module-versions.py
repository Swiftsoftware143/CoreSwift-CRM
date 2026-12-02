#!/usr/bin/env python3
"""Stamp the console's `?v=` cache-buster from each module's OWN bytes.

Why this exists (measured 2026-12-02): `index.html` loaded `/modules/mail-compliance.js?v=274e2b2742`
and that token was frozen at a release weeks old — it is not the file's hash. The edge caches a
`/modules/*.js` response for four hours, so a shipped console change was INVISIBLE to a browser that
had already loaded the page: the URL never changed, so neither did the cached bytes. The app's own
publish script copies files faithfully and never touches `?v=`, so nothing bumped it.

Rule: the query is the first ten hex characters of the module file's md5. When the module changes the
URL changes, the edge fetches the new file, and a page that was mid-flight can never mix a new shell
with a stale module (each module is versioned independently).

Idempotent by construction: re-running on unchanged bytes writes nothing.
"""

from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
ROOTS = [REPO / "www-app" / "coreswift", REPO / "www-admin"]
# A reference is `"/modules/<file>.js?v=<token>"`; we rewrite the token only.
REF = re.compile(r'(/modules/([A-Za-z0-9_.\-]+)\.js\?v=)([0-9a-fA-F]+)')


def md5_10(path: Path) -> str:
    return hashlib.md5(path.read_bytes()).hexdigest()[:10]


def stamp(root: Path, dry: bool = False) -> tuple[int, list[str]]:
    changed = 0
    notes: list[str] = []
    mods = root / "modules"
    for page in sorted(root.glob("*.html")):
        text = page.read_text(encoding="utf-8")
        hits = 0

        def repl(m: re.Match[str]) -> str:
            nonlocal hits
            name = m.group(2)
            target = mods / f"{name}.js"
            if not target.is_file():
                return m.group(0)  # a reference to a file this root does not carry: leave it alone
            want = md5_10(target)
            if m.group(3) == want:
                return m.group(0)
            hits += 1
            return f"{m.group(1)}{want}"

        new = REF.sub(repl, text)
        if new != text:
            if not dry:
                page.write_text(new, encoding="utf-8")
            changed += hits
            notes.append(f"{page.relative_to(REPO)}: {hits} token(s)")
    return changed, notes


def main() -> int:
    check = "--check" in sys.argv[1:]
    total = 0
    for root in ROOTS:
        if not root.is_dir():
            print(f"skip (no such root): {root}", file=sys.stderr)
            continue
        n, notes = stamp(root, dry=check)
        total += n
        for note in notes:
            print(("STALE " if check else "") + note)
    if check:
        if total:
            print(f"{total} stale module cache-buster token(s) — run: python3 scripts/stamp-module-versions.py")
            return 3
        print("module cache-busters are current")
        return 0
    print(f"stamped {total} token(s)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
