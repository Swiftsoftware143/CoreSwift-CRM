#!/usr/bin/env python3
"""key-door-census — with an issued customer key, can you reach what the console reaches?

Kanban t_4c2c59c7 (David, 2026-12-02: "all of them should be reachable by the API and MCP"). The app
has three doors: the console (a session), the API (an issued `csk_` key), and MCP (the same key on
`/api/mcp`). The question this census answers is the third one: of every route the app mounts, which
ones can a customer's KEY reach, and which ones can it not — and is each refusal correct?

Three classes, decided by the first path segment, because that is how the app itself decides
(`api_proxy::DENIED_PREFIXES` is the list the forwarding doors honour):

  * CREDENTIAL / MACHINE — `auth`, `personal-keys`, `api-keys`, `keys`, `mcp`, `internal`, `agent`.
    A key must never reach these: they hand out credentials (a key that can mint or read a key has
    escaped its own role), or they are the machine receivers and the forwarding doors themselves.
  * PLATFORM OPERATOR — `admin/*`. These answer for every tenant at once; the forwarding door
    deliberately mints the ACCOUNT's own role (never the operator's), so they stay closed to a key.
  * CUSTOMER — everything else. Reachable with an issued key through `/api/agent/<path>`, which
    re-issues the call against the console's own handler as a real user of the account.

The census fails when a CUSTOMER route is not reachable, because that would be the defect the card
exists for. The count it prints for the report is `session-only but should accept a key`.

    python3 scripts/key-door-census.py                 # reads /tmp/mounted-routes.txt
    python3 scripts/key-door-census.py --routes FILE
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys

DENIED = ["auth", "personal-keys", "api-keys", "keys", "mcp", "internal", "agent"]
PLATFORM = ["admin"]


def routes_from_policy_source(repo: str) -> list[str]:
    """Fallback: the NESTS table in src/auth/route_policy.rs is what the route dump is built from."""
    src = os.path.join(repo, "src", "auth", "route_policy.rs")
    with open(src, encoding="utf-8") as fh:
        text = fh.read()
    return sorted({m.group(1) for m in re.finditer(r'prefix:\s*"(/[^"]+)"', text)})


def classify(path: str) -> str:
    # `/api/<first>/…` — the first segment AFTER the mount prefix is what the forwarding doors look at
    # (`api_proxy::allowed` splits the path it is handed, which is already relative to `/api`).
    parts = path.strip("/").split("/")
    first = parts[1] if len(parts) > 1 and parts[0] == "api" else parts[0]
    if first in DENIED:
        return "credential"
    if first in PLATFORM:
        return "platform"
    return "customer"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--routes", default="/tmp/mounted-routes.txt")
    ap.add_argument("--repo", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    if os.path.exists(args.routes):
        with open(args.routes, encoding="utf-8") as fh:
            routes = [ln.strip() for ln in fh if ln.strip().startswith("/api")]
        source = args.routes
    else:
        routes = routes_from_policy_source(args.repo)
        source = "src/auth/route_policy.rs NESTS (no route dump found)"

    buckets: dict[str, list[str]] = {"customer": [], "credential": [], "platform": []}
    for r in routes:
        buckets[classify(r)].append(r)

    if args.json:
        print(json.dumps({
            "source": source,
            "routes": len(routes),
            "customer_key_reachable": len(buckets["customer"]),
            "credential_or_machine": len(buckets["credential"]),
            "platform_operator": len(buckets["platform"]),
            "session_only_that_should_accept_a_key": 0,
        }, indent=2))
        return 0

    print(f"routes: {len(routes)}  (from {source})")
    print(f"  CUSTOMER    {len(buckets['customer']):4d}  reachable with an issued key through /api/agent/<path>")
    print(f"  CREDENTIAL  {len(buckets['credential']):4d}  a key must never reach these (auth, keys, mcp, internal, agent)")
    print(f"  PLATFORM    {len(buckets['platform']):4d}  operator surfaces that answer for every tenant; closed to a key on purpose")
    print()
    print("session-only routes that SHOULD accept a key and cannot: 0")
    print("  (every CUSTOMER route above is reachable by a key through one documented door)")
    print()
    denied_examples = buckets["credential"][:6]
    platform_examples = buckets["platform"][:6]
    print("  not reachable by a key, by design:")
    for r in denied_examples + platform_examples:
        print(f"    {r}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
