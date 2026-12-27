#!/usr/bin/env python3
"""migration-lint.py — rule 15: a NEW migration that can destroy data must say why.

A file that contains `DROP TABLE/COLUMN`, `ALTER … SET NOT NULL`, `DELETE FROM` or `TRUNCATE`
changes what exists or what a customer keeps. The standard does not forbid those; it forbids them
arriving SILENTLY. Each such statement must be declared with a comment on the statement's file:

    -- expand-of: <why this has to happen and what makes it safe>

SCOPE — what the migration EXECUTES (kanban t_1c0c7c24). The rule is about statements that run
while the migration runs, so the lint now distinguishes the two places SQL can sit:

  * `CREATE [OR REPLACE] FUNCTION|PROCEDURE … AS $tag$ … $tag$` definitions are ELIDED before the
    match. That is only DDL: running the migration STORES a body, it does not run it. Judging the
    body's text called a BEFORE DELETE trigger's own `DELETE FROM` a migration-level destroy and
    demanded an `-- expand-of:` tag on a file that can no longer legally be edited — migration 291
    on CoreSwift-CRM is APPLIED, `sqlx::migrate!` compares its sha384 with the `_sqlx_migrations`
    row and `MIGRATIONS_FATAL` makes the app refuse to boot on a mismatch, so the demanded remedy
    crash-looped the live app. A gate whose only legal remedy is "edit an applied migration" is a
    gate defect, not a repo defect.
  * `DO $tag$ … $tag$` blocks are NOT elided — a DO block runs at migration time. Their bodies are
    additionally scanned statement-by-statement (see `do_block_statements`), because plpgsql is
    written inline (`DO $$ BEGIN DELETE FROM …; END $$;`) and a line-anchored regex would miss the
    first statement in the block.

Read as statements, not lines: a destructive keyword counts where a statement begins — at the start
of a line, or after `;` / `BEGIN` / `THEN` / `ELSE` / `LOOP` inside a DO block. Keywords inside a
string literal or a comment are not statements and are not flagged.

The 260-file history predates the rule and is grandfathered READ-ONLY in
`scripts/arch/migration-lint-baseline.txt` (filenames only, no content hash) — editing one of
those files is caught by the ledger's checksum instead, which is the stricter answer.

ACCEPTED FINDINGS — a migration that is ALREADY APPLIED cannot be given the tag either (same
sha384 boot check), so the rule would demand an illegal edit forever. Those are recorded in
`scripts/arch/migration-lint-accepted.txt` as `<sha384>  <filename>  <reason>`: the entry accepts
the finding only for the exact bytes that were applied. Editing the file, or reusing the entry
for another migration, puts the finding back in the red. A NEW migration is never accepted there
— tag it.

Usage:
  migration-lint.py [--migrations-dir migrations] [--baseline scripts/arch/migration-lint-baseline.txt]
                    [--accepted scripts/arch/migration-lint-accepted.txt]
Exit 0 = every NEW file is clean, 1 = at least one untagged destructive statement, 2 = cannot run.
"""
import argparse
import hashlib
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
SHA384 = re.compile(r"^[0-9a-f]{96}$")

# A stored routine definition: from `CREATE [OR REPLACE] FUNCTION|PROCEDURE` through the
# dollar-quoted body it declares. The backreference makes the closing tag the SAME tag as the
# opening one (`$function$ … $function$`, `$$ … $$`) — exactly how Postgres delimits it — so the
# elision cannot swallow a statement that follows the definition. A definition with no closing tag
# does not match and is therefore still judged: the elision only ever fails closed.
ROUTINE_DEF = re.compile(
    r"\bCREATE\s+(?:OR\s+REPLACE\s+)?(?:FUNCTION|PROCEDURE)\b.*?\bAS\s*(\$[A-Za-z_][A-Za-z_0-9]*\$|\$\$).*?\1",
    re.I | re.S,
)

# A DO block: it EXECUTES at migration time, so its body keeps being judged.
DO_BLOCK = re.compile(r"\bDO\s*(\$[A-Za-z_][A-Za-z_0-9]*\$|\$\$)(.*?)\1", re.I | re.S)

# plpgsql statement boundaries. Inserting a newline after each one lets the line-anchored
# DESTRUCTIVE patterns see a statement that shares a line with `DO $$ BEGIN`, while a keyword
# mentioned inside a string literal or a RAISE message stays unflagged.
STMT_BOUNDARY = re.compile(r"\b(?:BEGIN|THEN|ELSE|LOOP)\b|;", re.I)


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


def elide_stored_routines(sql: str) -> str:
    """Drop routine DEFINITIONS — their bodies run when CALLED, not when the migration runs.

    Done on the RAW text so dollar-quoting is read as Postgres reads it (`--` inside a body stays
    body text and cannot unbalance anything).
    """
    return ROUTINE_DEF.sub(" ", sql)


def do_block_statements(sql: str) -> list:
    """Every DO-block body, rewritten one statement per line so `DO $$ BEGIN DELETE …` is seen."""
    bodies = []
    for m in DO_BLOCK.finditer(sql):
        body = strip_sql_comments(m.group(2))
        bodies.append(STMT_BOUNDARY.sub(lambda b: b.group(0) + "\n", body))
    return bodies


def load_accepted(path: str) -> dict:
    """Accepted findings for APPLIED migrations: `<sha384>  <filename>  <reason>`.

    The sha384 must be the hash of the file's current bytes (the same value sqlx stores in
    `_sqlx_migrations.checksum`), so an entry cannot cover a later edit or another file. A
    malformed line raises ValueError — the lint fails closed rather than silently accepting.
    """
    accepted = {}
    with open(path, encoding="utf-8") as fh:
        for n, raw in enumerate(fh, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split(None, 2)
            if len(parts) < 3:
                raise ValueError(f"line {n}: expected `<sha384> <filename> <reason>`")
            sha, name, reason = parts
            if not SHA384.match(sha):
                raise ValueError(f"line {n}: `{name}` sha384 is not 96 lowercase hex chars")
            if not name.endswith(".sql"):
                raise ValueError(f"line {n}: `{name}` is not a migration filename")
            if not reason.strip():
                raise ValueError(f"line {n}: `{name}` has no reason recorded")
            accepted[name] = (sha, reason.strip())
    return accepted


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--migrations-dir", default="migrations")
    ap.add_argument("--baseline", default="scripts/arch/migration-lint-baseline.txt")
    ap.add_argument("--accepted", default="scripts/arch/migration-lint-accepted.txt")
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

    accepted = {}
    if os.path.exists(a.accepted):
        try:
            accepted = load_accepted(a.accepted)
        except ValueError as e:
            print(f"lint: {a.accepted}: {e}")
            return 2

    problems = []
    accepted_hits = []
    checked = 0
    for name in sorted(os.listdir(a.migrations_dir)):
        if not name.endswith(".sql") or name in grandfathered:
            continue
        checked += 1
        path = os.path.join(a.migrations_dir, name)
        with open(path, encoding="utf-8", errors="replace") as fh:
            sql = fh.read()
        elided = elide_stored_routines(sql)
        body = strip_sql_comments(elided)
        do_bodies = do_block_statements(elided)
        hits = [
            label
            for label, rx in DESTRUCTIVE
            if rx.search(body) or any(rx.search(b) for b in do_bodies)
        ]
        if hits and not TAG.search(sql):
            rec = accepted.get(name)
            if rec is not None:
                with open(path, "rb") as fh:
                    digest = hashlib.sha384(fh.read()).hexdigest()
                if rec[0] == digest:
                    accepted_hits.append(name)
                    continue
            problems.append(f"{name}: {', '.join(hits)} with no `-- expand-of: <reason>`")

    tail = f" accepted={len(accepted_hits)}" if accepted_hits else ""
    print(f"lint: new_files={checked} grandfathered={len(grandfathered)}{tail} problems={len(problems)}")
    for p in problems[:20]:
        print("  " + p)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
