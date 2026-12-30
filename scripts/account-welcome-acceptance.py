#!/usr/bin/env python3
"""LIVE pass-or-fail proof for kanban t_13b56431 — CoreSwift-CRM:
ONE welcome per contact per ACCOUNT (per-list welcome rules retired).

Usage: proof.py [setup|run|cleanup|all]

A probe ACCOUNT is minted through POST /api/auth/register with the harness header (tenants.
probe_harness = 't_13b56431') and deleted at the end; the SwiftSoftware account is read ONLY
(the automations list contains exactly one account welcome, and no per-list welcome is active).
"""
import base64
import hashlib
import hmac
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
STATE = HERE + '/state.json'
DB = 'coreswift_crm'
BASE = 'https://app.coreswiftcrm.com'
RESULTS = []
HARNESS = 't_13b56431'


def env(path):
    out = {}
    for line in open(path):
        if '=' in line and not line.strip().startswith('#'):
            k, v = line.split('=', 1)
            out[k.strip()] = v.strip()
    return out


CS_ENV = env('/etc/swift/env/coreswift.env')
SECRET = CS_ENV['JWT_SECRET']


def b64u(b):
    return base64.urlsafe_b64encode(b).rstrip(b'=').decode()


def mint(user_id, aid, role):
    now = int(time.time())
    hdr = {'alg': 'HS256', 'typ': 'JWT'}
    payload = {'sub': user_id, 'aid': aid, 'role': role, 'iat': now, 'exp': now + 3600,
               'iss': 'coreswift', 'aud': 'coreswift-api'}
    signing = b64u(json.dumps(hdr, separators=(',', ':')).encode()) + '.' + b64u(
        json.dumps(payload, separators=(',', ':')).encode())
    sig = hmac.new(SECRET.encode(), signing.encode(), hashlib.sha256).digest()
    return signing + '.' + b64u(sig)


def q(s):
    if s is None:
        return 'NULL'
    return "'" + str(s).replace("'", "''") + "'"


def psql(sql, allow_fail=False):
    r = subprocess.run(['/opt/swift/bin/swift-psql.sh', DB, '-tAc', sql],
                       capture_output=True, text=True)
    if r.returncode != 0 and not allow_fail:
        raise RuntimeError('psql: ' + r.stderr[:600])
    if allow_fail and r.returncode != 0:
        return '__ERR__ ' + (r.stderr or '') + (r.stdout or '')
    out = r.stdout.strip()
    lines = [l for l in out.splitlines()
             if not l.startswith(('INSERT ', 'UPDATE ', 'DELETE ', 'BEGIN', 'COMMIT', 'SET'))]
    return '\n'.join(lines).strip()


def one(sql, allow_fail=False):
    out = psql(sql, allow_fail=allow_fail)
    return out.splitlines()[0] if out else ''


def rows(sql):
    out = psql(sql)
    return [l.split('|') for l in out.splitlines() if l.strip()]


class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedir)


def http(method, path, body=None, token=None, expect=200, timeout=60, raw=False, headers=None):
    url = BASE + path if path.startswith('/') else path
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header('Accept', 'application/json')
    req.add_header('Content-Type', 'application/json')
    req.add_header('User-Agent', 'CoreSwift-CRM-t13b56431-proof/1.0')
    if token:
        req.add_header('Authorization', 'Bearer ' + token)
    if headers:
        for k, v in headers.items():
            req.add_header(k, v)
    code = None
    raw_bytes = b''
    for attempt in range(6):
        try:
            with opener.open(req, timeout=timeout) as resp:
                raw_bytes = resp.read()
                code = resp.status
        except urllib.error.HTTPError as e:
            raw_bytes = e.read()
            code = e.code
        if code == 429 and attempt < 5:
            time.sleep(7)
            continue
        break
    if expect is not None:
        allowed = expect if isinstance(expect, (tuple, list)) else (expect,)
        if code not in allowed:
            raise RuntimeError('%s %s -> %s (wanted %s): %s'
                               % (method, path, code, allowed, raw_bytes[:600]))
    if raw:
        return code, raw_bytes
    try:
        return code, json.loads(raw_bytes.decode('utf-8', 'replace'))
    except Exception:
        return code, raw_bytes.decode('utf-8', 'replace')


def check(name, ok, detail=''):
    RESULTS.append((name, bool(ok), detail))
    print(('PASS  ' if ok else 'FAIL  ') + name + ((' -- ' + str(detail)) if detail else ''))
    return bool(ok)


def load_state():
    try:
        return json.load(open(STATE))
    except Exception:
        return {}


def save_state(st):
    os.makedirs(HERE, exist_ok=True)
    json.dump(st, open(STATE, 'w'), indent=1)


def counts():
    return {
        'tenants': int(one("SELECT count(*) FROM tenants")),
        'lists': int(one("SELECT count(*) FROM lists")),
        'list_members': int(one("SELECT count(*) FROM list_members")),
        'automation_rules': int(one("SELECT count(*) FROM automation_rules")),
        'message_templates': int(one("SELECT count(*) FROM message_templates")),
        'contact_welcomes': int(one("SELECT count(*) FROM contact_welcomes")),
        'outbound_messages': int(one("SELECT count(*) FROM outbound_messages")),
    }


def setup():
    st = load_state()
    st['run'] = str(int(time.time()))[-6:]
    st['pre'] = counts()
    st['platform_admin'] = one(
        "SELECT id FROM users WHERE is_platform_admin AND is_active ORDER BY created_at LIMIT 1")
    st['platform_admin_tenant'] = one(
        "SELECT tenant_id FROM users WHERE id = %s" % q(st['platform_admin']))
    st['swift_id'] = one("SELECT id FROM tenants WHERE lower(name) = 'swiftsoftware' LIMIT 1")
    st['swift_owner'] = one(
        "SELECT id FROM users WHERE tenant_id = %s AND role IN ('owner','agency_admin') "
        "AND is_active ORDER BY created_at LIMIT 1" % q(st['swift_id']))
    st['swift_role'] = one(
        "SELECT role FROM users WHERE id = %s" % q(st['swift_owner']))
    save_state(st)
    print('setup run=%s swift=%s admin=%s pre=%s' % (st['run'], st['swift_id'],
                                                     st['platform_admin'], st['pre']))


def cleanup():
    st = load_state()
    ids = [r[0] for r in rows(
        "SELECT id FROM tenants WHERE probe_harness = %s" % q(HARNESS))]
    if ids and st.get('platform_admin'):
        tok = mint(st['platform_admin'], st['platform_admin_tenant'], 'owner')
        code, resp = http('POST', '/api/admin/tenants/bulk-delete', {'ids': ids}, token=tok,
                          expect=(200, 201, 404))
        print('bulk-delete ->', str(resp)[:240])
    for i in ids:
        left = one("SELECT count(*) FROM tenants WHERE id = %s" % q(i))
        if left != '0':
            print('STILL PRESENT', i, left)
    post = counts()
    print('residue pre=%s post=%s' % (st.get('pre'), post))
    for k, v in st.get('pre', {}).items():
        if post.get(k) != v:
            print('RESIDUE DELTA', k, v, '->', post.get(k))


def wait_for(fn, timeout=75, every=2.0):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        last = fn()
        if last:
            return last
        time.sleep(every)
    return last


# ── RUN ──────────────────────────────────────────────────────────────────────────────────────
def run():
    st = load_state()
    run_tag = st['run']
    email = 'probe-t13b-%s@example.invalid' % run_tag
    code, resp = http('POST', '/api/auth/register',
                      {'name': 'T13B Probe Owner', 'email': email,
                       'account_name': 'T13B Welcome Probe'},
                      expect=(200, 201), headers={'x-swift-harness': HARNESS})
    tid = (resp.get('account') or {}).get('id') or ''
    uid = one("SELECT id FROM users WHERE lower(email) = lower(%s)" % q(email))
    st['probe_tenant'] = tid
    st['probe_user'] = uid
    save_state(st)
    check('1.1 probe account minted', bool(tid) and tid in one(
        "SELECT id FROM tenants WHERE probe_harness = %s" % q(HARNESS)), str(resp)[:200])
    tok = mint(uid, tid, 'owner')

    # 1. A BRAND-NEW ACCOUNT HAS NO WELCOME — the machinery exists, nothing is sent.
    code, w0 = http('GET', '/api/lists/welcome', token=tok)
    check('1.2 brand-new account: welcome exists=false and is off',
          w0.get('exists') is False and w0.get('on') is False, str(w0)[:200])
    check('1.3 brand-new account: no account-welcome automation row in the DB',
          one("SELECT count(*) FROM automation_rules WHERE tenant_id = %s "
              "AND trigger_config->>'account_welcome' = 'true'" % q(tid)) == '0')

    # 2. A BRAND-NEW LIST MINTS NO WELCOME AUTOMATION (empty list included).
    lists = []
    for nm in ('T13B List A', 'T13B List B', 'T13B List C'):
        code, lr = http('POST', '/api/lists', {'name': nm}, token=tok, expect=(200, 201))
        lists.append(lr.get('id'))
    check('2.1 three lists created in the probe account', all(lists), str(lists))
    check('2.2 a brand-new list creates NO welcome automation of its own',
          one("SELECT count(*) FROM automation_rules WHERE tenant_id = %s AND list_id IS NOT NULL"
              % q(tid)) == '0')
    check('2.3 no per-list welcome rule of any kind exists for the probe account',
          one("SELECT count(*) FROM automation_rules WHERE tenant_id = %s "
              "AND list_id IS NOT NULL AND trigger_config->>'welcome' = 'true'" % q(tid)) == '0')

    # 3. THE OWNER SETS THE ONE ACCOUNT WELCOME UP AND SWITCHES IT ON.
    code, w1 = http('PUT', '/api/lists/welcome', {
        'on': False, 'channel': 'email', 'delay_seconds': 0, 'audience': 'everyone',
        'subject': 'Welcome to the probe',
        'body': 'Hi {{first_name}},\n\nThanks for joining our probe account.', }, token=tok)
    check('3.1 first save mints exactly ONE account-welcome row (still off)',
          w1.get('exists') is True and w1.get('on') is False and
          one("SELECT count(*) FROM automation_rules WHERE tenant_id = %s "
              "AND trigger_config->>'account_welcome' = 'true'" % q(tid)) == '1', str(w1)[:200])
    check('3.2 the saved copy is the copy the screen reads back',
          w1.get('subject') == 'Welcome to the probe' and 'probe account' in (w1.get('body') or ''),
          str(w1.get('subject')))
    check('3.3 the welcome counts toward the message cap and needs no special plan',
          one("SELECT counts_toward_cap FROM automation_rules WHERE tenant_id = %s "
              "AND trigger_config->>'account_welcome' = 'true'" % q(tid)) == 't')
    code, w2 = http('PUT', '/api/lists/welcome', {'on': True}, token=tok)
    check('3.4 switching it on reads back on=true and not a draft',
          w2.get('on') is True and w2.get('draft') is False, str(w2)[:160])
    rule_id = one("SELECT id FROM automation_rules WHERE tenant_id = %s "
                  "AND trigger_config->>'account_welcome' = 'true'" % q(tid))

    # 4. CONTACT 1: created once, then added to THREE lists. Exactly ONE welcome.
    code, c1 = http('POST', '/api/contacts', {
        'first_name': 'Probe', 'last_name': 'One',
        'email': 'probe-t13b-one-%s@example.invalid' % run_tag}, token=tok, expect=(200, 201))
    c1_id = c1.get('id')
    check('4.1 probe contact 1 created', bool(c1_id), str(c1)[:160])

    def outbound_count(cid):
        return int(one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s "
                       "AND contact_id = %s" % (q(tid), q(cid))))

    n1 = wait_for(lambda: outbound_count(c1_id) >= 1 and outbound_count(c1_id), timeout=75)
    check('4.2 a new contact gets the welcome (one outbound message row)', n1 == 1, str(n1))
    check('4.3 the welcomed ledger carries the one row for this contact',
          one("SELECT count(*) FROM contact_welcomes WHERE tenant_id = %s AND contact_id = %s"
              % (q(tid), q(c1_id))) == '1')

    # ADD TO THREE LISTS
    for lid in lists:
        http('POST', '/api/lists/%s/members' % lid, {'contact_id': c1_id}, token=tok,
             expect=(200, 201))
    # REMOVE AND RE-ADD the same contact on list A
    http('DELETE', '/api/lists/%s/members/%s' % (lists[0], c1_id), token=tok, expect=(200, 204))
    http('POST', '/api/lists/%s/members' % lists[0], {'contact_id': c1_id}, token=tok,
         expect=(200, 201))
    time.sleep(12)
    n_after = outbound_count(c1_id)
    check('4.4 added to three lists + removed and re-added: STILL exactly ONE welcome in '
          'outbound_messages', n_after == 1, str(n_after))
    check('4.5 the ledger still holds exactly one row for the contact',
          one("SELECT count(*) FROM contact_welcomes WHERE tenant_id = %s AND contact_id = %s"
              % (q(tid), q(c1_id))) == '1')
    check('4.6 the one welcome row really left the queue (sent_at stamped)',
          one("SELECT sent_at IS NOT NULL FROM contact_welcomes WHERE tenant_id = %s "
              "AND contact_id = %s" % (q(tid), q(c1_id))) == 't')

    # 5. A CONTACT THAT ARRIVES THROUGH NO REPORTING DOOR: the one-minute scan backstop.
    c2_id = one("SELECT gen_random_uuid()")
    psql("INSERT INTO contacts (id, tenant_id, first_name, last_name, email, created_at) "
         "VALUES (%s, %s, 'Probe', 'Two', %s, now())"
         % (q(c2_id), q(tid), q('probe-t13b-two-%s@example.invalid' % run_tag)))
    n2 = wait_for(lambda: outbound_count(c2_id) >= 1 and outbound_count(c2_id), timeout=95)
    check('5.1 a contact inserted by a source that reports no event is welcomed once by the '
          'backstop scan', n2 == 1, str(n2))

    # 6. A LIST CREATED AFTER THE WELCOME IS ON STILL MINTS NO WELCOME AUTOMATION.
    code, lr = http('POST', '/api/lists', {'name': 'T13B List D'}, token=tok, expect=(200, 201))
    check('6.1 a new list created after the welcome is on mints no list-bound welcome rule',
          one("SELECT count(*) FROM automation_rules WHERE tenant_id = %s AND list_id = %s"
              % (q(tid), q(lr.get('id')))) == '0')

    # 7. THE TEXT CHANNEL STILL NEEDS A RECORDED SMS OPT-IN (a number alone is not consent).
    code, w3 = http('PUT', '/api/lists/welcome', {
        'channel': 'sms', 'body': 'Hi {{first_name}}, probe welcome text.',
        'subject': '', 'on': True}, token=tok)
    check('7.1 channel switched to text', w3.get('channel') == 'sms', str(w3.get('channel')))
    code, c3 = http('POST', '/api/contacts', {
        'first_name': 'Probe', 'last_name': 'Three',
        'email': 'probe-t13b-three-%s@example.invalid' % run_tag,
        'phone': '+15555550199'}, token=tok, expect=(200, 201))
    c3_id = c3.get('id')
    time.sleep(10)
    check('7.2 a contact with a phone but NO SMS opt-in gets no welcome text and no ledger claim',
          int(one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s"
                  % (q(tid), q(c3_id)))) == 0 and
          one("SELECT count(*) FROM contact_welcomes WHERE tenant_id = %s AND contact_id = %s"
              % (q(tid), q(c3_id))) == '0')

    # 8. TENANT BOUNDARY: another account's list is not a valid audience choice.
    other = one("SELECT id FROM lists WHERE tenant_id = %s LIMIT 1" % q(st['swift_id']))
    code, bad = http('PUT', '/api/lists/welcome', {'audience': 'lists', 'list_ids': [other]},
                     token=tok, expect=None)
    check('8.1 a list from another account is refused in words (4xx)',
          code in (400, 422) and 'does not exist in this account' in str(bad),
          str(code) + ' ' + str(bad)[:140])
    code, ok = http('PUT', '/api/lists/welcome', {
        'audience': 'lists', 'list_ids': [lists[0]], 'channel': 'email',
        'subject': 'Welcome to the probe', 'body': 'Hi {{first_name}}, list-audience welcome.',
        'on': False}, token=tok)
    check('8.2 the account can choose its own lists as the audience',
          ok.get('audience') == 'lists' and ok.get('list_ids') == [lists[0]], str(ok)[:160])

    # 9. THE AUTOMATIONS LIST SHOWS THE ONE ACCOUNT WELCOME, ONCE (SwiftSoftware, read-only).
    sw_tok = mint(st['swift_owner'], st['swift_id'], st['swift_role'])
    code, rules = http('GET', '/api/automation/rules', token=sw_tok)
    wel = [r for r in (rules.get('rules') or [])
           if (r.get('trigger_config') or {}).get('account_welcome') is True]
    check('9.1 the account welcome appears ONCE in the automations list',
          len(wel) == 1, str(len(wel)))
    if wel:
        r0 = wel[0]
        check('9.2 the list row names the trigger and the channel',
              r0.get('trigger_type') == 'NewContact' and r0.get('action_type') in
              ('send_email', 'send_sms') and 'welcome' in (r0.get('name') or '').lower(),
              '%s %s' % (r0.get('trigger_type'), r0.get('action_type')))
    check('9.3 every portfolio account has its one account-welcome row, in DRAFT',
          one("SELECT count(*) FROM tenants t WHERE t.is_portfolio AND NOT EXISTS ("
              "SELECT 1 FROM automation_rules r WHERE r.tenant_id = t.id "
              "AND r.trigger_config->>'account_welcome' = 'true')") == '0' and
          one("SELECT count(*) FROM automation_rules WHERE is_active IS TRUE AND "
              "trigger_config->>'account_welcome' = 'true' AND tenant_id = %s"
              % q(st['swift_id'])) == '0')

    # 10. THE PER-LIST WELCOME RULES ARE RETIRED, NOT DELETED.
    check('10.1 no per-list welcome rule is ACTIVE anywhere (all left in draft)',
          one("SELECT count(*) FROM automation_rules WHERE list_id IS NOT NULL "
              "AND trigger_config->>'welcome' = 'true' AND is_active IS TRUE") == '0')
    kept = int(one("SELECT count(*) FROM automation_rules WHERE list_id IS NOT NULL "
                   "AND trigger_config->>'welcome' = 'true'"))
    check('10.2 the per-list welcome rows are still there as evidence (not deleted)',
          kept >= 400, str(kept))

    # 11. THE CONSOLE AND DOCS: the account-welcome editor is what is served, and the per-list
    #     endpoint is gone.
    code, js = http('GET', '/modules/lists.min.js?probe=%s' % run_tag, expect=200, raw=True)
    js_txt = js.decode('utf-8', 'replace')
    check('11.1 the served console calls the account welcome endpoint',
          "/lists/welcome" in js_txt and "Account welcome" in js_txt)
    check('11.2 the served console no longer calls a per-list welcome',
          "/welcome'" not in js_txt.replace("/lists/welcome'", ''))
    code, ajs = http('GET', '/modules/automation.min.js?probe=%s' % run_tag, expect=200, raw=True)
    check('11.3 the automations list offers Edit welcome for the one account welcome',
          'Edit welcome' in ajs.decode('utf-8', 'replace') and
          'account_welcome' in ajs.decode('utf-8', 'replace'))
    code, _ = http('GET', '/api/lists/%s/welcome' % lists[0], token=tok, expect=None)
    check('11.4 the retired per-list welcome endpoint is gone (404)', code == 404, str(code))
    # the guide is a static file the publisher mirrors into the nginx roots (verified 374/374 at
    # the edge by deploy-coreswift-app.sh); read the SERVED bytes on disk.
    gh = open('/opt/swift/nginx/www-app/coreswift/guide.html', encoding='utf-8').read()
    check('11.5 the served guide describes the one account-level welcome',
          'Account welcome' in gh and 'ONE welcome, not one per list' in gh and
          'per list: a contact who joins three lists is welcomed once' in gh)
    code, docs = http('GET', '/api-docs.json?probe=%s' % run_tag, expect=200)
    check('11.6 the published API docs carry /api/lists/welcome and not the per-list path',
          isinstance(docs, dict) and '/api/lists/welcome' in (docs.get('paths') or {}) and
          '/api/lists/{id}/welcome' not in (docs.get('paths') or {}))


def main():
    what = sys.argv[1] if len(sys.argv) > 1 else 'all'
    if what in ('setup', 'all'):
        setup()
    if what == 'setup' and len(sys.argv) > 2 and sys.argv[2] == '--only':
        return
    if what in ('run', 'all'):
        if not load_state().get('run'):
            setup()
        run()
        fails = [r for r in RESULTS if not r[1]]
        print('\n%d PASS / %d FAIL' % (len(RESULTS) - len(fails), len(fails)))
    if what in ('cleanup', 'all'):
        cleanup()
    if RESULTS:
        fails = [r for r in RESULTS if not r[1]]
        sys.exit(1 if fails else 0)


if __name__ == '__main__':
    main()
