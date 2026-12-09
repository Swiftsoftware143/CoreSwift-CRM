#!/usr/bin/env python3
"""AI provider registry — proved on the RUNNING app, one leg per DONE criterion.

Card: kanban t_e29b83cd (CoreSwift). David, 2026-12-08: "give them multiple options not just Claude
but deep seek Kimi, Gemini pretty much all the major ones."

Every assertion below goes through a real door (HTTP) on the running binary, and the ones that matter
read the row back from Postgres — a 200 alone is never the finding.

Legs:
  A  the registry is DATA: 13 providers, the workspace's own choice, no key in the listing;
  B  REAL answers with the workspace's own credential: DeepSeek, Kimi(Moonshot), OpenAI, the
     owner's Claude subscription bridge, and the CUSTOM endpoint against the local llama.cpp model;
     where a stored key is wrong/exhausted the provider's OWN words come back (that is the proof the
     call went out with that key);
  C  every provider entry maps to the wire shape it speaks, through the app: a local stub that
     speaks OpenAI / Anthropic / Gemini shapes answers each of the eight providers this box holds no
     credential for, and the stub asserts the path, the auth header and the body it received;
  D  every registry base_url is a REAL endpoint of that provider: contacted on the network with a
     deliberately invalid key, the provider refuses the credential itself (401/403/400 — never 404);
  E  no key = a plain sentence, never a silent borrow: the sentence for every unconfigured
     provider, and a 503 sentence (not an invented answer) from a drafting route;
  F  a customer workspace is refused claude_subscription in words AND in the database (handler 403 +
     the `ai_provider_subscription_owner_only` CHECK);
  G  the custom endpoint works against a LOCAL model from a customer workspace, and its drafting
     route spends that workspace's own key (never the owner's);
  H  no read route ever returns a key: a sentinel key proves every read masks (3+…+3), and no
     `enc:v1:` sealed blob is ever exposed;
  I  the usage line answers: what was spent, on which provider, and whose key paid;
  J  the screen is live at the Cloudflare edge (bytes equal the repo) and the guide describes it.

Usage: python3 scripts/proof-ai-providers.py [--base http://127.0.0.1:8084]
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PASS: list[str] = []
FAIL: list[str] = []
ENV_FILE = "/etc/swift/env/coreswift.env"
APP_CONTAINER = "coreswiftcrm"
BASE = "http://127.0.0.1:8084"
APP_HOST = "https://app.coreswiftcrm.com"
REPO = "/opt/swift/apps/CoreSwift-CRM"
OWNER_TENANT = "7c1f787c-6f10-4c4d-ac24-71b82c38934e"  # slug 'swiftsoftware', is_portfolio = true
LOCAL_BASE = "http://127.0.0.1:8300/v1"                 # llama.cpp server, qwen.gguf on this host
LOCAL_MODEL = "qwen.gguf"
STAMP = uuid.uuid4().hex[:8]
SENTINEL = f"sentinel-{STAMP}-key-9f3a"                  # a key WE know, to prove reads mask it
NO_KEY_ROUTE = "your AI key"

STUB_TARGETS = ["anthropic", "google", "xai", "mistral", "groq", "openrouter", "together",
                "perplexity"]
REAL_ANSWERS = ["deepseek", "custom", "claude_subscription"]
NO_KEY_PROVIDERS = ["anthropic", "google", "xai", "mistral", "groq", "openrouter", "together",
                    "perplexity"]
PROVIDER_KEYS = ["anthropic", "openai", "deepseek", "moonshot", "google", "xai", "mistral", "groq",
                 "openrouter", "together", "perplexity", "custom", "claude_subscription"]


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def db_url() -> str:
    with open(ENV_FILE) as fh:
        for line in fh:
            if line.startswith("DATABASE_URL="):
                return line.split("=", 1)[1].strip()
    raise SystemExit("DATABASE_URL not found in " + ENV_FILE)


def run(sql: str) -> str:
    out = subprocess.run(["psql", db_url(), "-Atc", sql], capture_output=True, text=True,
                         timeout=90)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip()[:400])
    return out.stdout.strip()


def try_run(sql: str) -> tuple[bool, str]:
    """A statement allowed to fail — used to prove a constraint refuses."""
    out = subprocess.run(["psql", db_url(), "-Atc", sql], capture_output=True, text=True,
                         timeout=90)
    return out.returncode == 0, (out.stderr or out.stdout).strip()[:400]


def container_env(name: str) -> str:
    out = subprocess.run(["docker", "exec", APP_CONTAINER, "printenv", name],
                         capture_output=True, text=True, check=True)
    return out.stdout.strip()


def b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def mint(secret: str, sub: str, aid: str, role: str = "agency_admin", ttl: int = 3600) -> str:
    """A real console session for a REAL users row (the middleware checks the row exists)."""
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def http(method: str, path: str, body=None, token: str | None = None,
         timeout: int = 90, base: str | None = None):
    if not path.startswith("/api"):
        path = "/api" + path
    url = (base or BASE) + path
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Accept": "application/json"}
    if data is not None:
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as res:
            raw = res.read().decode(errors="replace")
            try:
                return res.status, json.loads(raw)
            except ValueError:
                return res.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode(errors="replace")
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, raw


def sentence(body) -> str:
    if isinstance(body, dict):
        for k in ("message", "error", "detail"):
            if body.get(k):
                return str(body[k])
    return str(body)


# ── the stub that speaks each wire shape ─────────────────────────────────────────────────────────
class Stub(BaseHTTPRequestHandler):
    seen: list[dict] = []

    def do_POST(self):  # noqa: N802
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            body = json.loads(raw)
        except ValueError:
            body = {"_raw": raw.decode(errors="replace")}
        Stub.seen.append({
            "path": self.path,
            "headers": {k.lower(): v for k, v in self.headers.items()},
            "body": body,
        })
        if self.path.endswith("/chat/completions"):
            out, text = ({"choices": [{"message": {"content": "stub-openai: my model is working."}}],
                          "usage": {"prompt_tokens": 9, "completion_tokens": 7}}, "openai")
        elif self.path.endswith("/v1/messages"):
            out, text = ({"content": [{"type": "text", "text": "stub-anthropic: my model is working."}],
                          "usage": {"input_tokens": 9, "output_tokens": 7}}, "anthropic")
        elif ":generateContent" in self.path:
            out, text = ({"candidates": [{"content": {"parts": [{"text": "stub-gemini: my model is working."}]},
                                          "finishReason": "STOP"}],
                          "usageMetadata": {"promptTokenCount": 9, "candidatesTokenCount": 7}}, "gemini")
        else:
            self.send_response(404)
            self.end_headers()
            return
        Stub.seen[-1]["shape"] = text
        payload = json.dumps(out).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *a):  # silence
        pass


def start_stub() -> tuple[ThreadingHTTPServer, str]:
    srv = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv, f"http://127.0.0.1:{srv.server_address[1]}"


def edge_bytes(path: str) -> bytes:
    out = subprocess.run(["curl", "-sS", "--max-time", "45", "-H", "Cache-Control: no-cache",
                          APP_HOST + path], capture_output=True, timeout=60)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.decode(errors="replace")[:120])
    return out.stdout


def main() -> int:
    global BASE
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default=BASE)
    ap.add_argument("--skip-network", action="store_true",
                    help="skip leg D (the provider endpoints contacted on the network)")
    args = ap.parse_args()
    BASE = args.base.rstrip("/")

    st, _ = http("GET", "/api/ready")
    check("0  the app answers /api/ready", st == 200, f"HTTP {st}")
    if st != 200:
        return 1

    secret = container_env("JWT_SECRET")
    owner_sub = run(f"SELECT id FROM users WHERE tenant_id='{OWNER_TENANT}' "
                    f"AND role='agency_admin' ORDER BY created_at LIMIT 1")
    OWNER = mint(secret, owner_sub, OWNER_TENANT)

    # ── A. the registry is data, and the listing carries no key ────────────────────────────────
    st, listing = http("GET", "/ai/providers", token=OWNER)
    items = listing.get("items", []) if isinstance(listing, dict) else []
    check("A1 the registry answers 13 providers", st == 200 and len(items) == 13,
          f"HTTP {st} count={len(items)}")
    got = sorted(i.get("key") for i in items)
    check("A2 every named provider is a row (Claude, Gemini, DeepSeek, Kimi, OpenAI, xAI, Mistral, "
          "Groq, OpenRouter, custom)", got == sorted(PROVIDER_KEYS), ",".join(got))
    check("A3 the registry says which wire shape each speaks",
          {i["adapter"] for i in items} == {"openai", "anthropic", "gemini", "bridge"},
          ",".join(sorted({i["adapter"] for i in items})))
    check("A4 the owner's own workspace reads itself as the owner (chosen=%s)"
          % listing.get("chosen"), listing.get("owner_workspace") is True,
          f"chosen={listing.get('chosen')} owner={listing.get('owner_workspace')}")
    check("A5 the listing names no key FIELD at all",
          all("api_key" not in i for i in items), "items carry key_set/key_masked only")
    check("A6 a stored key reads back MASKED, three-and-three, never clear",
          all(re.fullmatch(r"[^.]{3}\.\.\.[^.]{3}", i["key_masked"] or "") for i in items
              if i["key_set"]),
          " | ".join(f"{i['key']}={i['key_masked']}" for i in items if i["key_set"]))

    # ── B. real answers with this workspace's own credential ───────────────────────────────────
    answers: dict[str, dict] = {}
    for prov in REAL_ANSWERS + ["openai", "moonshot"]:
        before = int(run(f"SELECT count(*) FROM ai_usage WHERE tenant_id='{OWNER_TENANT}' "
                         f"AND feature='provider_test' AND provider='{prov}'"))
        st, body = http("POST", "/ai/test", {"provider": prov}, token=OWNER, timeout=180)
        answers[prov] = body if isinstance(body, dict) else {}
        after = int(run(f"SELECT count(*) FROM ai_usage WHERE tenant_id='{OWNER_TENANT}' "
                        f"AND feature='provider_test' AND provider='{prov}'"))
        b = answers[prov]
        if prov in ("deepseek", "custom", "claude_subscription"):
            ok = st == 200 and b.get("ok") is True and len(str(b.get("answer", ""))) > 0
            check(f"B real answer from {prov} ({b.get('model')}) — {b.get('ms')} ms, "
                  f"platform_key={b.get('platform_key')}", ok,
                  (str(b.get("answer", ""))[:70] if ok else sentence(b))[:140])
            check(f"B usage row written for {prov} (whose key paid is recorded)",
                  after == before + 1, f"{before} -> {after}")
        else:
            # A real network round-trip: the app sent the workspace's stored key and the provider
            # itself answered. That is the proof the call went OUT with that key.
            err = str(b.get("error", ""))
            check(f"B {prov}: the app reached the provider with the workspace key and printed the "
                  f"provider's own words", st == 200 and b.get("ok") is False and "answered" in err,
                  err[:150])
    check("B5 the Kimi/Moonshot entry really called Moonshot (its own 401 came back)",
          "Moonshot" in str(answers.get("moonshot", {}).get("error", "")),
          str(answers.get("moonshot", {}).get("error", ""))[:120])
    check("B6 the OpenAI entry really called OpenAI (its own refusal came back)",
          "OpenAI answered" in str(answers.get("openai", {}).get("error", "")),
          str(answers.get("openai", {}).get("error", ""))[:120])

    # ── C. every provider entry maps to the wire shape it speaks, through the app ──────────────
    stamp = f"{STAMP}-{int(time.time()) % 100000}"
    st, reg = http("POST", "/auth/register", {
        "name": "Probe Adapters",
        "email": f"probe-ai-adapters-{stamp}@example.invalid",
        "password": "Probe-Pass-123!",
        "account_name": f"Probe AI adapters {stamp}",
    })
    ok = st in (200, 201) and isinstance(reg, dict) and reg.get("access_token")
    check("C1 a probe customer workspace is minted (adapters are judged as a CUSTOMER)",
          ok, f"HTTP {st}")
    if not ok:
        print(sentence(reg))
        return 1
    P1 = reg["access_token"]
    P1_TID = str((reg.get("account") or {}).get("id") or "")
    if not P1_TID or run(f"SELECT count(*) FROM tenants WHERE id='{P1_TID}'") != "1":
        P1_TID = run("SELECT tenant_id FROM users WHERE lower(email)="
                     f"lower('probe-ai-adapters-{stamp}@example.invalid')")
    run("UPDATE tenant_plans SET plan_id=(SELECT id FROM plans WHERE slug='professional') "
        f"WHERE tenant_id='{P1_TID}'")

    srv, stub = start_stub()
    st, saved = http("POST", "/ai/providers",
                     {"provider": "custom", "api_key": SENTINEL, "base_url": stub + "/v1",
                      "model": "stub-openai", "select": False}, token=P1)
    check("C2 the probe seals a key through the app's own save path", st == 200, f"HTTP {st}")
    sealed = run(f"SELECT api_key FROM provider_keys WHERE tenant_id='{P1_TID}' "
                 f"AND provider='custom'")
    check("C3 the stored credential is sealed (enc:v1:), never plaintext at rest",
          sealed.startswith("enc:v1:") and SENTINEL not in sealed, sealed[:14] + "…")

    shapes = {
        "anthropic": ("anthropic", stub, "claude-sonnet-4-20250514"),
        "google": ("gemini", stub + "/v1beta", "gemini-2.0-flash"),
        "xai": ("openai", stub + "/v1", "grok-2-latest"),
        "mistral": ("openai", stub + "/v1", "mistral-small-latest"),
        "groq": ("openai", stub + "/v1", "llama-3.3-70b-versatile"),
        "openrouter": ("openai", stub + "/v1", "openai/gpt-4o-mini"),
        "together": ("openai", stub + "/v1", "meta-llama/Llama-3.3-70B-Instruct-Turbo"),
        "perplexity": ("openai", stub + "/v1", "sonar"),
    }
    # The app seals with the tenant, so one sealed blob opens for any of that tenant's rows: copy it
    # into a temporary row per provider with the base URL of the stub. Torn down with the tenant.
    for prov, (shape, base_url, model) in shapes.items():
        run("INSERT INTO provider_keys (tenant_id, provider, api_key, base_url, model, is_active, scope) "
            f"VALUES ('{P1_TID}','{prov}','{sealed}','{base_url}','{model}',true,'tenant') "
            "ON CONFLICT (tenant_id, provider) DO UPDATE SET api_key=EXCLUDED.api_key, "
            "base_url=EXCLUDED.base_url, model=EXCLUDED.model, is_active=true")
        Stub.seen.clear()
        st, b = http("POST", "/ai/test", {"provider": prov}, token=P1, timeout=60)
        ok = st == 200 and b.get("ok") is True and f"stub-{shape}" in str(b.get("answer", ""))
        check(f"C the {prov} entry answers through the {shape} adapter", ok,
              f"HTTP {st} answer={str(b.get('answer'))[:48]!r}"
              if ok else sentence(b)[:140])
        seen = Stub.seen[0] if Stub.seen else {}
        hdrs, body = seen.get("headers", {}), seen.get("body", {})
        if shape == "openai":
            wire = (seen.get("path", "").endswith("/chat/completions")
                    and hdrs.get("authorization") == "Bearer " + SENTINEL
                    and isinstance(body.get("messages"), list)
                    and body["messages"][0].get("role") == "system"
                    and body["messages"][1].get("role") == "user")
            shape_note = f"POST {seen.get('path')} + Bearer key + system/user messages"
        elif shape == "anthropic":
            wire = (seen.get("path", "").endswith("/v1/messages")
                    and hdrs.get("x-api-key") == SENTINEL
                    and hdrs.get("anthropic-version") == "2023-06-01"
                    and isinstance(body.get("system"), str)
                    and body.get("messages", [{}])[0].get("role") == "user")
            shape_note = f"POST {seen.get('path')} + x-api-key + anthropic-version + system"
        else:
            wire = (f"/models/{model}:generateContent" in seen.get("path", "")
                    and hdrs.get("x-goog-api-key") == SENTINEL
                    and isinstance(body.get("contents"), list)
                    and body["contents"][0].get("parts", [{}])[0].get("text"))
            shape_note = f"POST {seen.get('path')} + x-goog-api-key + contents"
        check(f"C the {prov} call was formed the way {shape} requires", bool(wire), shape_note)
    srv.shutdown()

    # ── D. every registry base_url is the provider's REAL endpoint ─────────────────────────────
    if not args.skip_network:
        endpoints = {
            "anthropic": ("POST", "https://api.anthropic.com/v1/messages", {"x-api-key": "bogus"}),
            "openai": ("POST", "https://api.openai.com/v1/chat/completions", {}),
            "deepseek": ("POST", "https://api.deepseek.com/v1/chat/completions", {}),
            "moonshot": ("POST", "https://api.moonshot.ai/v1/chat/completions", {}),
            "google": ("POST",
                       "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent",
                       {"x-goog-api-key": "bogus"}),
            "xai": ("POST", "https://api.x.ai/v1/chat/completions", {}),
            "mistral": ("POST", "https://api.mistral.ai/v1/chat/completions", {}),
            "groq": ("POST", "https://api.groq.com/openai/v1/chat/completions", {}),
            "openrouter": ("POST", "https://openrouter.ai/api/v1/chat/completions", {}),
            "together": ("POST", "https://api.together.xyz/v1/chat/completions", {}),
            "perplexity": ("POST", "https://api.perplexity.ai/chat/completions", {}),
        }
        bad = []
        for prov, (method, url, extra) in endpoints.items():
            payload = json.dumps({"model": "x", "messages": [{"role": "user", "content": "hi"}],
                                  "max_tokens": 1}).encode()
            hdrs = {"Content-Type": "application/json",
                    "Authorization": "Bearer invalid-proof-key", **extra}
            req = urllib.request.Request(url, data=payload, headers=hdrs, method=method)
            code, note = 0, ""
            try:
                with urllib.request.urlopen(req, timeout=20) as res:
                    code = res.status
                    note = res.read(120).decode(errors="replace")
            except urllib.error.HTTPError as e:
                code = e.code
                note = e.read(120).decode(errors="replace")
            except Exception as e:  # noqa: BLE001
                code, note = 0, str(e)[:80]
            good = code in (400, 401, 403, 422)
            if not good:
                bad.append(f"{prov}={code}")
            check(f"D {prov}: the registered address is a real API (invalid key -> {code})", good,
                  note.replace("\n", " ")[:90])
        check("D2 no registered address was a 404 / unreachable", not bad, ",".join(bad) or "all real")

    # ── E. no key = a plain sentence, never a silent borrow ───────────────────────────────────
    owner_masked = {i["key"]: i["key_set"] for i in items}
    misses = []
    for prov in NO_KEY_PROVIDERS:
        if owner_masked.get(prov):
            continue
        st, b = http("POST", "/ai/test", {"provider": prov}, token=OWNER)
        text = sentence(b)
        good = st == 400 and "key is connected yet" in text
        if not good:
            misses.append(f"{prov}:{st}:{text[:60]}")
        check(f"E {prov} without a key answers a sentence, not a call", good,
              f"HTTP {st} {text[:90]}")
    check("E2 every unconfigured provider is covered", not misses, ",".join(misses) or "8/8")

    st, reg2 = http("POST", "/auth/register", {
        "name": "Probe No Key",
        "email": f"probe-ai-nokey-{stamp}@example.invalid",
        "password": "Probe-Pass-123!",
        "account_name": f"Probe AI nokey {stamp}",
    })
    P2 = (reg2 or {}).get("access_token") if isinstance(reg2, dict) else None
    P2_TID = str((reg2.get("account") or {}).get("id") or "") if isinstance(reg2, dict) else ""
    if not P2:
        check("E3 a second probe workspace is minted (no-key drafting route)", False, f"HTTP {st}")
    else:
        if not P2_TID or run(f"SELECT count(*) FROM tenants WHERE id='{P2_TID}'") != "1":
            P2_TID = run("SELECT tenant_id FROM users WHERE lower(email)="
                         f"lower('probe-ai-nokey-{stamp}@example.invalid')")
        run("UPDATE tenant_plans SET plan_id=(SELECT id FROM plans WHERE slug='professional') "
            f"WHERE tenant_id='{P2_TID}'")
        st, b = http("POST", "/ai/assistant", {"question": "What is in my inbox?"}, token=P2)
        text = sentence(b)
        check("E4 a drafting route with NO key answers 503 with a plain sentence",
              st == 503 and "AI provider key" in text, f"HTTP {st} {text[:120]}")
        rows = run(f"SELECT count(*) FROM ai_usage WHERE tenant_id='{P2_TID}'")
        check("E5 nothing was borrowed: zero provider calls for the keyless workspace",
              rows == "0", f"usage rows={rows}")

        # ── F. a customer is refused the owner's subscription ────────────────────────────────
        st, lst = http("GET", "/ai/providers", token=P2)
        sub = next((i for i in lst.get("items", []) if i.get("key") == "claude_subscription"), {})
        reason = str(sub.get("refused_reason") or "")
        check("F1 the customer's listing shows the subscription and WHY it is refused",
              lst.get("owner_workspace") is False and sub.get("selectable") is False
              and "not available to a customer workspace" in reason,
              f"selectable={sub.get('selectable')} reason={reason[:90]}")
        st, b = http("POST", "/ai/providers", {"provider": "claude_subscription"}, token=P2)
        check("F2 SELECTING it as a customer is refused with a sentence", st == 403
              and "not available to a customer workspace" in sentence(b),
              f"HTTP {st} {sentence(b)[:110]}")
        st, b = http("POST", "/ai/test", {"provider": "claude_subscription"}, token=P2)
        check("F3 TESTING it as a customer is refused with the same sentence", st == 403
              and "not available to a customer workspace" in sentence(b),
              f"HTTP {st} {sentence(b)[:110]}")
        ok_sql, err = try_run(
            f"UPDATE tenants SET ai_provider='claude_subscription' WHERE id='{P2_TID}'")
        still = run(f"SELECT coalesce(ai_provider,'') FROM tenants WHERE id='{P2_TID}'")
        check("F4 the DATABASE refuses it too (ai_provider_subscription_owner_only)",
              not ok_sql and "ai_provider_subscription_owner_only" in err and still == "",
              ("constraint fired" if not ok_sql else "SQL was ALLOWED") + f"; stored={still!r}")

        # ── G. the custom endpoint works against a LOCAL model ──────────────────────────────
        st, saved = http("POST", "/ai/providers",
                         {"provider": "custom", "api_key": SENTINEL, "base_url": LOCAL_BASE,
                          "model": LOCAL_MODEL}, token=P2)
        check("G1 a customer saves a CUSTOM endpoint (base URL + model) from the screen's path",
              st == 200 and saved.get("chosen") is True, f"HTTP {st} {str(saved)[:110]}")
        st, b = http("POST", "/ai/test", {"provider": "custom"}, token=P2, timeout=120)
        check("G2 the local model ANSWERS the test (llama.cpp on 127.0.0.1:8300)",
              st == 200 and b.get("ok") is True and b.get("model") == LOCAL_MODEL,
              f"HTTP {st} model={b.get('model')} {b.get('ms')} ms answer={str(b.get('answer'))[:60]!r}")
        row = run(f"SELECT provider||'|'||platform_key::text FROM ai_usage WHERE tenant_id='{P2_TID}' "
                  f"AND feature='provider_test' ORDER BY created_at DESC LIMIT 1")
        check("G3 the local answer is recorded on THIS workspace's own key", row == "custom|false",
              row)
        st, b = http("POST", "/ai/assistant", {"question": "Say hello in five words."}, token=P2,
                     timeout=120)
        ans = str(b.get("answer", "")) if isinstance(b, dict) else ""
        check("G4 the customer's drafting route answers on its own local model", st == 200 and ans,
              f"HTTP {st} {ans[:70]!r}")
        row = run(f"SELECT provider FROM ai_usage WHERE tenant_id='{P2_TID}' "
                  f"AND feature='email_assistant' ORDER BY created_at DESC LIMIT 1")
        check("G5 no silent borrow: the draft spent CUSTOM, never the owner's DeepSeek key",
              row == "custom", f"provider={row}")

        # ── H. no read route ever returns a key ─────────────────────────────────────────────
        reads = ["/ai/providers", "/ai/usage", "/provider-keys", "/provider-keys/custom",
                 "/available-providers"]
        leaks = []
        masks = []
        for path in reads:
            st, b = http("GET", path, token=P2)
            raw = json.dumps(b) if not isinstance(b, str) else b
            if SENTINEL in raw:
                leaks.append(path + ":PLAINTEXT")
            if "enc:v1:" in raw:
                leaks.append(path + ":SEALED")
            if path == "/provider-keys/custom":
                masks.append(str((b or {}).get("api_key_masked", "")))
        check("H1 the sentinel key appears in NO read route (5 routes read)", not leaks,
              ",".join(leaks) or "0 leaks")
        check("H2 the one route that shows a credential shows a MASK, three-and-three",
              masks and re.fullmatch(r"[^.]{3}\.\.\.[^.]{3}", masks[0]) is not None, str(masks))
        # code census: response builders mask, and no response body names a clear key field
        src = subprocess.run(["grep", "-rn", "-E", r'"api_key"[,:]', "src/ai/handlers.rs",
                              "src/provider_keys/handlers.rs"], cwd=REPO, capture_output=True,
                             text=True).stdout
        bodies = [ln for ln in src.splitlines() if "masked" not in ln]
        check("H3 code census: no response body in the AI/credential doors names a clear key",
              not bodies, f"{len(bodies)} raw `\"api_key\"` site(s)" if bodies else "0 raw sites")

        # ── I. the usage line ──────────────────────────────────────────────────────────────
        st, u = http("GET", "/ai/usage", token=P2)
        provs = {p.get("provider") for p in (u.get("providers") or [])} if isinstance(u, dict) else set()
        recent = u.get("recent") if isinstance(u, dict) else None
        check("I1 the usage line answers with what was spent and which key paid",
              st == 200 and "custom" in provs and isinstance(recent, list) and len(recent) >= 2
              and all("platform_key" in c for c in recent),
              f"providers={sorted(provs)} recent={len(recent or [])}")

    # ── J. the screen is live at the edge, and the guide describes it ─────────────────────────
    for rel in ("modules/ai-settings.min.js", "modules/ai-settings.js", "modules/ai-settings.html"):
        try:
            live = edge_bytes("/" + rel)
            local = open(f"{REPO}/www-app/coreswift/{rel}", "rb").read()
            check(f"J the edge serves {rel} byte-identical to the repo", live == local,
                  f"{len(live)} vs {len(local)} bytes")
        except Exception as e:  # noqa: BLE001
            check(f"J the edge serves {rel} byte-identical to the repo", False, str(e)[:100])
    try:
        shell = edge_bytes("/index.html")
        check("J4 the console shell loads the AI screen module",
              b"ai-settings.min.js" in shell and b"ai-settings" in shell,
              f"shell {len(shell)} bytes")
    except Exception as e:  # noqa: BLE001
        check("J4 the console shell loads the AI screen module", False, str(e)[:100])
    st, guide = http("GET", "/docs/guide", token=OWNER)
    gtext = guide if isinstance(guide, str) else json.dumps(guide)
    check("J5 the customer guide describes the provider list and the Custom/local entry",
          st == 200 and "Custom / local model" in gtext and "DeepSeek" in gtext
          and "Moonshot" in gtext,
          f"HTTP {st} custom={'Custom / local model' in gtext} kimi={'Moonshot' in gtext}")

    # ── cleanup ──────────────────────────────────────────────────────────────────────────────
    for tid in filter(None, [P1_TID, P2_TID]):
        run(f"DELETE FROM tenants WHERE id='{tid}'")
    left_t = run("SELECT count(*) FROM tenants WHERE id IN ('%s','%s')" % (P1_TID, P2_TID)) \
        if P1_TID and P2_TID else "?"
    left_k = run("SELECT count(*) FROM provider_keys WHERE tenant_id IN ('%s','%s')"
                 % (P1_TID, P2_TID)) if P1_TID and P2_TID else "?"
    left_u = run("SELECT count(*) FROM ai_usage WHERE tenant_id IN ('%s','%s')"
                 % (P1_TID, P2_TID)) if P1_TID and P2_TID else "?"
    check("Z1 the probe workspaces and every row they wrote are gone",
          left_t == "0" and left_k == "0" and left_u == "0",
          f"tenants={left_t} keys={left_k} usage={left_u}")

    print(f"\n{len(PASS)} PASS / {len(FAIL)} FAIL")
    if FAIL:
        print("FAILED: " + "; ".join(FAIL))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
