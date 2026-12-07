#!/usr/bin/env python3
"""migration-lint.py — rule 15: a NEW migration that can destroy data must say why.

A file that contains `DROP TABLE/COLUMN`, `ALTER … SET NOT NULL`, `DELETE FROM` or `TRUNCATE`
changes what exists or what a customer keeps. The standard does not forbid those; it forbids them
arriving SILENTLY. Each such statement must be declared with a comment on the statement's file:

    -- expand-of: <why this has to happen and what makes it safe>

The 260-file history predates the rule and is grandfathered READ-ONLY in
`scripts/arch/migration-lint-baseline.txt` (filenames only, no content hash) — editing one of
those files is caught by the ledger's checksum instead, which is the stricter answer.

Usage:
  migration-lint.py [--migrations-dir migrations] [--baseline scripts/arch/migration-lint-baseline.txt]
Exit 0 = every NEW file is clean, 1 = at least one untagged destructive statement, 2 = cannot run.
"""
import argparse
import os
import re
import sys

DESTRUCTIVE = [
    ("DROP TABLE", re.compile(r"^\s*drop\s+table\b", re.I | re.M)),
    ("DROP COLUMN", re.compile(r"^\s*alter\s+table\b[^;]*?\bdrop\s+column\b", re.I | re.M | re.S)),
    ("SET NOT NULL", re.compile(r"^\s*alter\s+table\b[^;]*?\bset\s+not\s+null\b", re.I | re.M | re.S)),
    ("DELETE FROM", re.compile(r"^\s*delete\s+from\b", re.I | re.M)),
    ("TRUNCATE", re.compile(r"^\s*truncate\b", re.I | re.M)),
]
TAG = re.compile(r"--\s*expand-of:\s*\S+")


def strip_sql_comments(sql: str) -> str:
    """Ignore statements that only appear inside comments.

    A migration may legitimately document the old shape (`-- was: DROP TABLE x`) or explain why a
    destructive statement is *not* used. The lint judges executable SQL only — a comment cannot
    drop a table, and flagging one trains the reader to ignore the lint.
    """
    out = []
    for line in sql.splitlines():
        # `--` starts a comment; inside a string literal, `--` is data, but this lint errs toward
        # reading the file as SQL statements at line start, which is how migrations are written.
        out.append(line.split("--", 1)[0])
    return "\n".join(out)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--migrations-dir", default="migrations")
    ap.add_argument("--baseline", default="scripts/arch/migration-lint-baseline.txt")
    a = ap.parse_args()

    if not os.path.isdir(a.migrations_dir):
        print(f"lint: no migrations dir at {a.migrations_dir}")
        return 2

    grandfathered = set()
    if os.path.exists(a.baseline):
        with open(a.baseline, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if line and not line.startswith("#"):
                    grandfathered.add(line)
    else:
        print(f"lint: no baseline at {a.baseline} — every file would be judged as NEW")
        return 2

    problems = []
    checked = 0
    for name in sorted(os.listdir(a.migrations_dir)):
        if not name.endswith(".sql") or name in grandfathered:
            continue
        checked += 1
        path = os.path.join(a.migrations_dir, name)
        with open(path, encoding="utf-8", errors="replace") as fh:
            sql = fh.read()
        body = strip_sql_comments(sql)
        hits = [label for label, rx in DESTRUCTIVE if rx.search(body)]
        if hits and not TAG.search(sql):
            problems.append(f"{name}: {', '.join(hits)} with no `-- expand-of: <reason>`")

    print(f"lint: new_files={checked} grandfathered={len(grandfathered)} problems={len(problems)}")
    for p in problems[:20]:
        print("  " + p)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
