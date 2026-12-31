#!/usr/bin/env python3
"""LIVE pass-or-fail proof for kanban t_0a9c4d69 — CoreSwift-CRM: THE PLAYBOOK LIBRARY v5
(80 playbooks, 9 categories, 16 packs; the three protections enforced in code).

Usage: proof.py [setup|run|cleanup|all]

Every probe account is minted through POST /api/auth/register with the harness header
(tenants.probe_harness = 't_0a9c4d69') and deleted at the end. Probe plans are raised to
Professional through SQL (the tier the card's flows need). The legal/privacy release gate and one
shared playbook wording are changed ONLY for the duration of the run and restored in cleanup().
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

HERE = '/opt/swift/audits/t_0a9c4d69'
STATE = HERE + '/state.json'
DB = 'coreswift_crm'
BASE = 'https://app.coreswiftcrm.com'
RESULTS = []
HARNESS = 't_0a9c4d69'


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
        raise RuntimeError('psql: ' + r.stderr[:600] + ' :: ' + sql[:200])
    if allow_fail and r.returncode != 0:
        return '__ERR__ ' + (r.stderr or '') + (r.stdout or '')
    out = r.stdout.strip()
    lines = [l for l in out.splitlines()
             if not l.startswith(('INSERT ', 'UPDATE ', 'DELETE ', 'BEGIN', 'COMMIT', 'SET'))]
    return '\n'.join(lines).strip()


def one(sql, allow_fail=False):
    out = psql(sql, allow_fail=allow_fail)
    return out.splitlines()[0] if out else ''


class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedir)


def http(method, path, body=None, token=None, expect=200, timeout=90, raw=False, headers=None):
    url = BASE + path if path.startswith('/') else path
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header('Accept', 'application/json')
    req.add_header('Content-Type', 'application/json')
    req.add_header('User-Agent', 'CoreSwift-CRM-t0a9c4d69-proof/1.0')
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


TABLES = ['tenants', 'library_installs', 'library_pack_installs', 'library_answers',
          'library_check_confirmations', 'library_playbooks', 'library_packs',
          'email_campaigns', 'email_campaign_steps', 'outbound_messages', 'pipelines',
          'pipeline_stages', 'tasks', 'message_templates', 'tickets']


def counts():
    return {t: int(one('SELECT count(*) FROM %s' % t)) for t in TABLES}


def setup():
    st = load_state()
    st['run'] = str(int(time.time()))[-6:]
    st['pre'] = counts()
    st['platform_admin'] = one(
        "SELECT id FROM users WHERE is_platform_admin AND is_active ORDER BY created_at LIMIT 1")
    st['platform_admin_tenant'] = one(
        "SELECT tenant_id FROM users WHERE id = %s" % q(st['platform_admin']))
    # Snapshot what the run temporarily changes, so cleanup can put it back exactly.
    st['gate_before'] = one(
        "SELECT coalesce(confirmed_by,'') || '|' || coalesce(confirmed_at::text,'') "
        "FROM library_release_gates WHERE gate = 'legal_privacy_review'")
    st['lib_before'] = psql(
        "SELECT code || '::' || version || '::' || content_hash || '::' || messages::text "
        "FROM library_playbooks WHERE code = 'fill-a-slow-night'")
    save_state(st)
    print('setup run=%s admin=%s pre=%s' % (st['run'], st['platform_admin'], st['pre']))


def register_probe(st, key, email, account_name):
    code, resp = http('POST', '/api/auth/register',
                      {'name': 'T0A9 Probe %s' % key, 'email': email,
                       'account_name': account_name},
                      expect=(200, 201), headers={'x-swift-harness': HARNESS})
    tid = (resp.get('account') or {}).get('id') or ''
    uid = one("SELECT id FROM users WHERE lower(email) = lower(%s)" % q(email))
    # Professional (rank 2): the tier that includes industry playbooks, packs and the report.
    psql("DELETE FROM tenant_plans WHERE tenant_id = %s;" % q(tid))
    psql("INSERT INTO tenant_plans (tenant_id, plan_id, status) SELECT %s, id, 'active' FROM plans "
         "WHERE slug = 'professional';" % q(tid))
    st[key] = {'tenant': tid, 'user': uid, 'email': email}
    save_state(st)
    return tid, uid


def set_answers(token, business, service, link, sender, industry):
    code, resp = http('PUT', '/api/playbook-library/answers',
                      {'business': business, 'service': service, 'link': link,
                       'sender': sender, 'industry': industry}, token=token)
    return resp


def wait_outbound(tenant, contact, campaign, want, secs=100):
    """Wait for the campaign runner (60s tick, woken on enrolment) to write a queued message."""
    deadline = time.time() + secs
    last = None
    while time.time() < deadline:
        last = one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s "
                   "AND template_data->>'campaign_id' = %s" % (q(tenant), q(contact), q(campaign)))
        if (want and int(last) > 0) or (not want and int(last) == 0 and time.time() > deadline - secs + 25):
            return int(last)
        time.sleep(6)
    return int(last or 0)


DESIGN_COUNTS = {
    'Any business': 10, 'Home services': 17, 'Delivery, auto and pets': 10, 'Health': 9,
    'Professional services': 11, 'Restaurants': 6, 'Creators and influencers': 8,
    'Marketing agencies': 2, 'Government contracting': 7,
}


def run():
    st = load_state()
    run_tag = st['run']
    admin_tok = mint(st['platform_admin'], st['platform_admin_tenant'], 'owner')

    # ── accounts ──────────────────────────────────────────────────────────────────────────────
    a_tid, a_uid = register_probe(st, 'A', 'probe-a-%s@example.invalid' % run_tag, 'T0A9 Courier Co')
    a = mint(a_uid, a_tid, 'owner')
    e_tid, e_uid = register_probe(st, 'E', 'probe-e-%s@example.invalid' % run_tag, 'T0A9 Second Co')
    e = mint(e_uid, e_tid, 'owner')
    b_tid, b_uid = register_probe(st, 'B', 'probe-b-%s@example.invalid' % run_tag, 'T0A9 Realty Co')
    b = mint(b_uid, b_tid, 'owner')
    c_tid, c_uid = register_probe(st, 'C', 'probe-c-%s@example.invalid' % run_tag, 'T0A9 Dental Co')
    c = mint(c_uid, c_tid, 'owner')
    d_tid, d_uid = register_probe(st, 'D', 'probe-d-%s@example.invalid' % run_tag, 'T0A9 GovCon Co')
    d = mint(d_uid, d_tid, 'owner')
    check('1.1 five probe accounts minted (Courier, second, Real estate, Dental, GovCon)',
          all([a_tid, e_tid, b_tid, c_tid, d_tid]))

    set_answers(a, 'Probe Courier Co', 'same-day delivery', 'https://probe.example/book', 'Dana', 'Courier')
    set_answers(e, 'Second Probe Co', 'courier runs', 'https://probe.example/e', 'Eli', 'Courier')
    set_answers(b, 'Probe Realty Co', 'home sales', 'https://probe.example/b', 'Rita', 'Real estate')
    set_answers(c, 'Probe Dental Co', 'dental care', 'https://probe.example/c', 'Dr Lee', 'Dental and medical')
    set_answers(d, 'Probe GovCon Co', 'federal services', 'https://probe.example/d', 'Gus', 'Government contracting')

    # ── 2. THE CATALOGUE: 80 playbooks, 9 categories, 16 packs, every count right ─────────────
    code, cat = http('GET', '/api/playbook-library/catalog', token=a)
    tot = cat.get('totals') or {}
    check('2.1 catalogue totals: 80 playbooks, 9 categories, 16 packs',
          tot.get('playbooks') == 80 and tot.get('categories') == 9 and tot.get('packs') == 16, str(tot))
    got = {c['name']: c['count'] for c in (cat.get('categories') or [])}
    check('2.2 every category shows its right count', got == DESIGN_COUNTS,
          'got=%s' % json.dumps(got, sort_keys=True))
    check('2.3 sum of category counts is 80 — each playbook sits in exactly one category',
          sum(got.values()) == 80, str(sum(got.values())))
    pack_names = [p['name'] for p in (cat.get('packs') or [])]
    hidden_packs = [n for n in pack_names if n in (
        'Law office complete pack', 'Dental and medical complete pack', 'Pharmacy complete pack')]
    check('2.4 Law office / Dental and medical / Pharmacy packs are hidden until the review is confirmed',
          not hidden_packs, str(pack_names)[:240])
    hid = [p['name'] for p in (cat.get('playbooks') or []) if p.get('hidden')]
    check('2.5 their own 13 playbooks are hidden too (Law office 4 + Dental 5 + Pharmacy 4)',
          len(hid) == 13 and 'Order ready reminder' in hid, '%s hidden' % len(hid))
    ref_hidden = [p for p in (cat.get('playbooks') or []) if p['name'] == 'Reviews and referrals'][0]
    check('2.6 "Reviews and referrals" is hidden inside Health and Professional services',
          'Health' in (ref_hidden.get('hidden_general_in') or [])
          and 'Professional services' in (ref_hidden.get('hidden_general_in') or []),
          str(ref_hidden.get('hidden_general_in')))
    gl = [p for p in (cat.get('playbooks') or []) if p['category'] == 'Any business'][0]
    check('2.7 general playbooks are hidden in Government contracting',
          'Government contracting' in (gl.get('hidden_general_in') or []))

    # ── 3. GATE: the hidden packs refuse to install, in words ────────────────────────────────
    code, r1 = http('POST', '/api/playbook-library/packs/pharmacy/install', {}, token=a,
                    expect=(400, 403, 409, 422))
    check('3.1 the Pharmacy pack refuses to install before the review is confirmed',
          'legal and privacy review' in json.dumps(r1), str(r1)[:200])
    code, r2 = http('POST', '/api/playbook-library/playbooks/order-ready-reminder/install', {}, token=a,
                    expect=(400, 403, 409, 422))
    check('3.2 a Pharmacy playbook refuses to install before the review is confirmed',
          'legal and privacy review' in json.dumps(r2), str(r2)[:200])
    check('3.3 the release gate row is unconfirmed in the database',
          one("SELECT coalesce(confirmed_at::text,'') FROM library_release_gates "
              "WHERE gate='legal_privacy_review'") == '')

    # ── 4. ANSWERS: saved once, filled into every message ─────────────────────────────────────
    code, ans = http('GET', '/api/playbook-library/answers', token=a)
    check('4.1 the four answers are saved and none is missing',
          ans.get('missing') == [] and ans['answers']['business'] == 'Probe Courier Co', str(ans)[:200])

    # ── 5. PACK INSTALL (Courier 10) under a minute, twice adds nothing, nothing sends ───────
    before = counts()
    a_camps_before = int(one("SELECT count(*) FROM email_campaigns WHERE tenant_id = %s" % q(a_tid)))
    t0 = time.time()
    code, pack = http('POST', '/api/playbook-library/packs/courier/install', {}, token=a)
    took = time.time() - t0
    mid = counts()
    check('5.1 the Courier pack installs 10 playbooks', pack.get('installed_count') == 10,
          'installed=%s skipped=%s' % (pack.get('installed_count'), pack.get('skipped_count')))
    check('5.2 installing the pack took under a minute', took < 60, '%.1fs' % took)
    inst_a = int(one("SELECT count(*) FROM library_installs WHERE tenant_id = %s" % q(a_tid)))
    camp_a = int(one("SELECT count(*) FROM email_campaigns WHERE tenant_id = %s" % q(a_tid)))
    check('5.3 the pack wrote 10 install rows and 10 draft campaigns',
          inst_a == 10 and camp_a == a_camps_before + 10,
          'installs=%s campaigns=%s (was %s)' % (inst_a, camp_a, a_camps_before))
    active = int(one("SELECT count(*) FROM email_campaigns WHERE tenant_id = %s AND status <> 'draft'"
                     % q(a_tid)))
    check('5.4 every installed campaign is a DRAFT (nothing active)', active == 0, 'active=%s' % active)
    check('5.5 nothing was sent: outbound_messages did not move',
          counts()['outbound_messages'] == before['outbound_messages'],
          '%s -> %s' % (before['outbound_messages'], counts()['outbound_messages']))
    mids = psql("SELECT count(*) FROM email_campaign_steps s JOIN email_campaigns c ON c.id = s.campaign_id "
                "WHERE c.tenant_id = %s AND c.template_code LIKE 'LIB-%%'" % q(a_tid))
    check('5.6 the pack installed its message steps', int(mids) > 0, 'steps=%s' % mids)
    code, pack2 = http('POST', '/api/playbook-library/packs/courier/install', {}, token=a)
    after = counts()
    check('5.7 installing the same pack twice adds nothing (0 installed, already_installed)',
          pack2.get('installed_count') == 0 and pack2.get('already_installed') is True,
          'installed=%s' % pack2.get('installed_count'))
    check('5.8 the second install changed no row at all (the first add is kept, nothing re-created)',
          (after['library_installs'] == mid['library_installs']
           and after['email_campaigns'] == mid['email_campaigns']
           and after['email_campaign_steps'] == mid['email_campaign_steps']
           and after['tasks'] == mid['tasks']
           and after['message_templates'] == mid['message_templates']
           and after['library_pack_installs'] == mid['library_pack_installs']
           and mid['library_installs'] == before['library_installs'] + 10
           and mid['email_campaigns'] == before['email_campaigns'] + 10
           and mid['library_pack_installs'] == before['library_pack_installs'] + 1),
          'installs %s campaigns %s' % (after['library_installs'], after['email_campaigns']))

    # ── 6. ONE PLAYBOOK: detail, answers filled, twice = nothing, turn on ─────────────────────
    before_e = counts()
    t0 = time.time()
    code, ins = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/install', {}, token=e)
    took = time.time() - t0
    check('6.1 one playbook installs under a minute', ins.get('installed') is True and took < 60,
          '%.1fs steps=%s tasks=%s drafts=%s' % (took, ins.get('steps'), ins.get('tasks'), ins.get('drafts')))
    check('6.2 it created its pipeline', bool(ins.get('pipeline_id')) and ins.get('pipeline_created') is True)
    code, det = http('GET', '/api/playbook-library/playbooks/delivery-inquiry-to-quote', token=e)
    joined = json.dumps(det.get('messages') or [])
    check('6.3 the account\'s answers appear in the messages and no field name is left',
          'Second Probe Co' in joined and 'https://probe.example/e' in joined
          and '{{contact.first_name}}' in joined
          and '{business}' not in joined and '{link}' not in joined
          and 'missing]' not in joined and '[First name]' not in joined, joined[:200])
    code, det4 = http('GET', '/api/playbook-library/playbooks/new-lead-to-booked', token=e)
    j4 = ' '.join(((m.get('subject') or '') + ' ' + (m.get('body') or ''))
                  for m in (det4.get('messages') or []))
    check('6.3b all four answers are filled into a playbook that uses them',
          'Second Probe Co' in j4 and 'courier runs' in j4 and 'Eli' in j4
          and 'https://probe.example/e' in j4 and '{' not in j4.replace('{{contact.first_name}}', '')
          and 'missing]' not in j4, j4[:200])
    step_text = psql("SELECT coalesce(string_agg(coalesce(subject,'') || ' ' || body, ' '), '') "
                     "FROM email_campaign_steps s JOIN email_campaigns c ON c.id = s.campaign_id "
                     "WHERE c.id = %s" % q(ins.get('campaign_id')))
    check('6.4 the installed campaign steps carry the answers, no raw field names',
          'Second Probe Co' in step_text and '{business}' not in step_text and 'missing]' not in step_text,
          step_text[:160])
    campaigns_before = counts()['email_campaigns']
    code, ins2 = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/install', {}, token=e)
    check('6.5 installing the same playbook twice adds nothing',
          ins2.get('already_installed') is True and ins2.get('installed') is False
          and counts()['email_campaigns'] == campaigns_before)
    code, on = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/turn-on', {}, token=e)
    check('6.6 turn on activates the campaign (and only then)',
          on.get('turned_on') is True
          and one("SELECT status FROM email_campaigns WHERE id = %s" % q(ins.get('campaign_id'))) == 'active')
    code, off = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/turn-off', {}, token=e)
    check('6.7 turn off puts it back to draft',
          one("SELECT status FROM email_campaigns WHERE id = %s" % q(ins.get('campaign_id'))) == 'draft')

    # ── 7. NO REFERRAL REWARD in Real estate (and the review-only playbook) ───────────────────
    code, bcat = http('GET', '/api/playbook-library/catalog', token=b)
    rr = [p for p in (bcat.get('playbooks') or []) if p['name'] == 'Reviews and referrals'][0]
    check('7.1 a Real estate account sees "Reviews and referrals" LOCKED: referral rewards stay off',
          rr.get('locked') is True and 'lawyer' in (rr.get('locked_reason') or ''), str(rr.get('locked_reason')))
    code, refused = http('POST', '/api/playbook-library/playbooks/reviews-and-referrals/install', {}, token=b,
                         expect=(400, 403, 409, 422))
    check('7.2 installing it is refused in words', 'referral' in json.dumps(refused).lower(), str(refused)[:160])
    code, ronly = http('POST', '/api/playbook-library/playbooks/review-request-only/install', {}, token=b)
    check('7.3 "Review request only" installs in a Real estate account', ronly.get('installed') is True)
    step_rows = psql("SELECT coalesce(string_agg(coalesce(subject,'') || ' ' || body, ' '), '') "
                     "FROM email_campaign_steps WHERE campaign_id = %s" % q(ronly.get('campaign_id')))
    check('7.4 its messages carry a review link and NO referral or reward wording',
          'review' in step_rows.lower() and 'referral' not in step_rows.lower()
          and 'reward' not in step_rows.lower(), step_rows[:160])
    referrals = one("SELECT count(*) FROM referrals WHERE tenant_id = %s" % q(b_tid))
    check('7.5 no referral reward record was created for the account', referrals == '0', referrals)

    # ── 8. CHECK-FIRST BLOCKS TURN-ON; the closing playbook passes the wire filter ───────────
    code, ctc = http('POST', '/api/playbook-library/playbooks/contract-to-closing/install', {}, token=b)
    check('8.1 "Contract to closing" installs (it has a Check first note)',
          ctc.get('installed') is True and ctc.get('campaign_id'), str(ctc)[:160])
    code, blocked = http('POST', '/api/playbook-library/playbooks/contract-to-closing/turn-on', {}, token=b,
                         expect=(400, 403, 409, 422))
    check('8.2 turn-on is refused until the Check first note is confirmed, naming it',
          'Check first' in json.dumps(blocked), str(blocked)[:200])
    check('8.3 the campaign is still a draft after the refusal',
          one("SELECT status FROM email_campaigns WHERE id = %s" % q(ctc.get('campaign_id'))) == 'draft')
    code, bad = http('POST', '/api/playbook-library/playbooks/contract-to-closing/confirm-check',
                     {'who': ''}, token=b, expect=(400, 409, 422))
    check('8.4 a confirmation with no name is refused', 'who' in json.dumps(bad).lower()
          or 'name' in json.dumps(bad).lower() or 'check' in json.dumps(bad).lower(), str(bad)[:160])
    code, ok = http('POST', '/api/playbook-library/playbooks/contract-to-closing/confirm-check',
                    {'who': 'Probe Owner'}, token=b)
    check('8.5 the confirmation records who and when',
          ok.get('confirmed') is True and ok.get('confirmed_by') == 'Probe Owner'
          and one("SELECT count(*) FROM library_check_confirmations WHERE tenant_id = %s AND "
                  "playbook_code = 'contract-to-closing' AND confirmed_by_name = 'Probe Owner'" % q(b_tid)) == '1')
    code, on2 = http('POST', '/api/playbook-library/playbooks/contract-to-closing/turn-on', {}, token=b,
                     expect=(200, 400, 422))
    check('8.6 after the confirmation turn-on succeeds — the shipped warning copy passes the wire filter',
          on2.get('turned_on') is True, str(on2)[:200])

    # ── 9. WIRE FRAUD: a real content filter on the send path ────────────────────────────────
    ctc_cid = ctc.get('campaign_id')
    body_orig = one("SELECT body FROM email_campaign_steps WHERE campaign_id = %s AND step_order = 1" % q(ctc_cid))
    psql("UPDATE email_campaign_steps SET body = %s WHERE campaign_id = %s AND step_order = 1"
         % (q('Hi {{contact.first_name}}, the seller changed banks. Please wire the deposit to account '
              'number 98765432, routing number 021000021 today. {sender}'.replace('{sender}', 'Rita')),
            q(ctc_cid)))
    code, bcontact = http('POST', '/api/contacts',
                          {'first_name': 'Wire', 'last_name': 'Probe', 'email': 'wire-%s@example.invalid' % run_tag},
                          token=b, expect=(200, 201))
    bcid = bcontact.get('id') or (bcontact.get('contact') or {}).get('id')
    out_before = counts()['outbound_messages']
    code, enrol = http('POST', '/api/campaigns/%s/enroll' % ctc_cid,
                       {'entity_type': 'contact', 'entity_id': bcid}, token=b, expect=(200, 201))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() WHERE campaign_id = %s" % q(ctc_cid))
    time.sleep(12)
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() WHERE campaign_id = %s "
         "AND status = 'active'" % q(ctc_cid))
    # the enrolment wake fires on enroll; give the runner a pass to reach the guard
    from_guard = ''
    for _ in range(8):
        from_guard = one("SELECT coalesce(string_agg(coalesce(guard_issue,''), ' '), '') "
                         "FROM email_campaign_steps WHERE campaign_id = %s" % q(ctc_cid))
        if from_guard:
            break
        time.sleep(8)
    check('9.1 the wire-fraud filter refused the edited message (guard_issue set)',
          'wiring' in from_guard.lower(), from_guard[:160])
    check('9.2 the campaign was paused and nothing was sent',
          one("SELECT status FROM email_campaigns WHERE id = %s" % q(ctc_cid)) == 'paused'
          and counts()['outbound_messages'] == out_before,
          'status=%s out=%s->%s' % (one("SELECT status FROM email_campaigns WHERE id = %s" % q(ctc_cid)),
                                    out_before, counts()['outbound_messages']))
    psql("UPDATE email_campaign_steps SET body = %s WHERE campaign_id = %s AND step_order = 1"
         % (q(body_orig), q(ctc_cid)))

    # ── 10. GOVCON: never sends automatically ────────────────────────────────────────────────
    code, gc = http('POST', '/api/playbook-library/playbooks/new-opportunity-to-bid-decision/install', {}, token=d)
    check('10.1 a Government contracting playbook installs its tasks and creates NO campaign',
          gc.get('installed') is True and not gc.get('campaign_id') and gc.get('tasks') == 3,
          str(gc)[:200])
    check('10.2 the account holds zero LIBRARY campaigns (nothing that could send)',
          one("SELECT count(*) FROM email_campaigns WHERE tenant_id = %s AND template_code LIKE 'LIB-%%'"
              % q(d_tid)) == '0')
    code, gcon = http('POST', '/api/playbook-library/playbooks/new-opportunity-to-bid-decision/turn-on', {},
                      token=d, expect=(400, 403, 409, 422))
    check('10.3 turn-on is refused: government contracting never sends a message automatically',
          'never sends' in json.dumps(gcon), str(gcon)[:200])
    check('10.4 still zero library campaigns after the refusal',
          one("SELECT count(*) FROM email_campaigns WHERE tenant_id = %s AND template_code LIKE 'LIB-%%'"
              % q(d_tid)) == '0')

    # ── 11. UPDATE: preview, then accept keeps the account's own edits ───────────────────────
    code, u0 = http('GET', '/api/playbook-library/updates', token=e)
    check('11.1 nothing is pending before the shared wording changes', u0.get('count') == 0, str(u0)[:120])
    code, ins3 = http('POST', '/api/playbook-library/playbooks/fill-a-slow-night/install', {}, token=e)
    edit_step = one("SELECT step_order FROM email_campaign_steps WHERE campaign_id = %s ORDER BY step_order LIMIT 1"
                    % q(ins3.get('campaign_id')))
    psql("UPDATE email_campaign_steps SET body = %s WHERE campaign_id = %s AND step_order = %s"
         % (q('Our own wording for this message. Second Probe Co'), q(ins3.get('campaign_id')), q(edit_step)))
    # the shared definition moves: message 2 gets new wording, version bumps
    psql("UPDATE library_playbooks SET messages = jsonb_set(messages, '{1,body}', "
         "to_jsonb('UPDATED shared wording for the second message'::text)), version = version + 1 "
         "WHERE code = 'fill-a-slow-night'")
    code, u1 = http('GET', '/api/playbook-library/updates', token=e)
    ups = [x for x in (u1.get('updates') or []) if x['playbook_code'] == 'fill-a-slow-night']
    check('11.2 the shared change shows as a pending update for the account that installed it',
          len(ups) == 1 and ups[0]['changes_count'] >= 1, str(u1)[:200])
    code, acc = http('POST', '/api/playbook-library/updates/fill-a-slow-night/accept', {}, token=e)
    check('11.3 accepting it applies the unedited message and KEEPS the edited one',
          acc.get('applied', 0) >= 1 and acc.get('kept_edits', 0) == 1, str(acc)[:240])
    kept_body = one("SELECT body FROM email_campaign_steps WHERE campaign_id = %s AND step_order = %s"
                    % (q(ins3.get('campaign_id')), q(edit_step)))
    check('11.4 the account\'s own wording survived the update', kept_body.startswith('Our own wording'),
          kept_body[:80])
    changed = psql("SELECT count(*) FROM email_campaign_steps WHERE campaign_id = %s AND body = "
                   "'UPDATED shared wording for the second message'"
                   % q(ins3.get('campaign_id')))
    check('11.5 the unedited message took the new shared wording', int(changed) == 1, 'steps=%s' % changed)
    # restore the shared row exactly
    parts = st['lib_before'].split('::', 3)
    psql("UPDATE library_playbooks SET version = %s, content_hash = %s, messages = %s::jsonb "
         "WHERE code = 'fill-a-slow-night'" % (q(parts[1]), q(parts[2]), q(parts[3].replace("\\n", "\n"))))

    # ── 12. ADMIN "INSTALL INTO": the client's own details, no other account touched ──────────
    code, accts = http('GET', '/api/playbook-library/accounts', token=admin_tok)
    check('12.1 a platform admin gets the account list for "Install into"',
          any(x['account_id'] == e_tid for x in (accts.get('accounts') or [])), str(accts)[:120])
    code, noadm = http('GET', '/api/playbook-library/accounts', token=a, expect=(403,))
    check('12.2 a non-admin account is refused the account list', code == 403)
    e_before = counts()
    code, placed = http('POST', '/api/playbook-library/playbooks/order-ready-reminder/install',
                        {'into': c_tid}, token=admin_tok, expect=(200, 400, 403, 422))
    # pharmacy is still gated at this point: the gate test below unblocks the industry
    check('12.3 an admin install into a gated account still respects the release gate',
          'legal and privacy review' in json.dumps(placed), str(placed)[:160])

    # ── 13. THE GATE CONFIRMED: law/dental/pharmacy open; privacy filter refuses details ─────
    code, gate_c = http('POST', '/api/playbook-library/gates/legal_privacy_review/confirm',
                        {'who': 'Proof Harness (temporary)'}, token=admin_tok)
    check('13.1 the owner records the legal/privacy review (who + when)',
          bool(gate_c.get('confirmed_at')) and gate_c.get('confirmed_by') == 'Proof Harness (temporary)')
    code, cat2 = http('GET', '/api/playbook-library/catalog', token=c)
    names2 = [p['name'] for p in (cat2.get('packs') or [])]
    check('13.2 once confirmed, the Dental pack is offered', 'Dental and medical complete pack' in names2)
    code, dent = http('POST', '/api/playbook-library/playbooks/new-patient-request-to-first-visit/install', {},
                      token=c)
    check('13.3 a Dental playbook now installs as a draft', dent.get('installed') is True)
    dent_step = one("SELECT body FROM email_campaign_steps WHERE campaign_id = %s AND step_order = 1"
                    % q(dent.get('campaign_id')))
    check('13.4 the shipped Dental copy says an emergency means call 911',
          '911' in dent_step and "don't send health details" in dent_step.lower(), dent_step[:160])
    code, dcheck = http('POST', '/api/playbook-library/playbooks/new-patient-request-to-first-visit/confirm-check',
                        {'who': 'Dr Lee'}, token=c)
    check('13.4b the Check first note is confirmed with a name', dcheck.get('confirmed') is True)
    psql("UPDATE email_campaign_steps SET body = %s WHERE campaign_id = %s AND step_order = 1"
         % (q('Hi {{contact.first_name}}, your diagnosis is ready to discuss. Call us.'), q(dent.get('campaign_id'))))
    code, blocked2 = http('POST', '/api/playbook-library/playbooks/new-patient-request-to-first-visit/turn-on',
                          {}, token=c, expect=(400, 422))
    check('13.5 turn-on refuses a message that carries a private health detail',
          'private' in json.dumps(blocked2).lower(), str(blocked2)[:200])
    psql("UPDATE email_campaign_steps SET body = %s WHERE campaign_id = %s AND step_order = 1"
         % (q(dent_step), q(dent.get('campaign_id'))))
    code, dent_on = http('POST', '/api/playbook-library/playbooks/new-patient-request-to-first-visit/turn-on',
                         {}, token=c)
    check('13.6 with the clean copy it turns on', dent_on.get('turned_on') is True)

    # ── 14. REVIEW REQUEST WAITS FOR AN OPEN PROBLEM; SALES FOLLOW-UP ONE AT A TIME ──────────
    code, rev = http('POST', '/api/playbook-library/playbooks/review-request-only/install', {}, token=e)
    code, rev_on = http('POST', '/api/playbook-library/playbooks/review-request-only/turn-on', {}, token=e,
                        expect=(200, 400, 422))
    check('14.1 the review-request playbook turns on', rev_on.get('turned_on') is True, str(rev_on)[:160])
    code, pcontact = http('POST', '/api/contacts',
                          {'first_name': 'Pat', 'last_name': 'Probe', 'email': 'pat-%s@example.invalid' % run_tag,
                           'phone': '+13055550141'}, token=e, expect=(200, 201))
    pcid = pcontact.get('id') or (pcontact.get('contact') or {}).get('id')
    psql("INSERT INTO tickets (id, tenant_id, subject, description, status, contact_id) VALUES "
         "(gen_random_uuid(), %s, 'Probe open problem', 'the job is not right yet', 'new', %s)"
         % (q(e_tid), q(pcid)))
    out0 = one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s"
               % (q(e_tid), q(pcid)))
    code, enr = http('POST', '/api/campaigns/%s/enroll' % rev.get('campaign_id'),
                     {'entity_type': 'contact', 'entity_id': pcid}, token=e, expect=(200, 201))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() WHERE campaign_id = %s"
         % q(rev.get('campaign_id')))
    # Give the runner a full tick (and its wake) while the problem is open: it must hold, not send.
    time.sleep(80)
    out1 = one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s"
               % (q(e_tid), q(pcid)))
    still_active = one("SELECT status FROM email_campaign_enrollments WHERE campaign_id = %s AND entity_id = %s"
                       % (q(rev.get('campaign_id')), q(pcid)))
    check('14.2 a customer with an open problem gets NO review request (the step waits, still active)',
          out1 == out0 == '0' and still_active == 'active', 'outbound=%s enrol=%s' % (out1, still_active))
    psql("UPDATE tickets SET status = 'closed', solved_at = now() WHERE tenant_id = %s AND contact_id = %s "
         "AND subject = 'Probe open problem'" % (q(e_tid), q(pcid)))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() WHERE campaign_id = %s AND status='active'"
         % q(rev.get('campaign_id')))
    sent = wait_outbound(e_tid, pcid, rev.get('campaign_id'), True, 100)
    check('14.3 once the problem is fixed, the review request goes out', sent >= 1, 'outbound=%s' % sent)

    # sales follow-up: industry playbook active AND general playbook active, same contact
    code, gen = http('POST', '/api/playbook-library/playbooks/new-lead-to-booked/install', {}, token=a)
    code, gen_on = http('POST', '/api/playbook-library/playbooks/new-lead-to-booked/turn-on', {}, token=a,
                        expect=(200, 400, 422))
    code, ind_on = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/turn-on', {},
                        token=a, expect=(200, 400, 422))
    check('14.4 the general and the industry sales playbooks are both on',
          gen_on.get('turned_on') is True and ind_on.get('turned_on') is True, '%s | %s' % (str(gen_on)[:100], str(ind_on)[:100]))
    code, scontact = http('POST', '/api/contacts',
                          {'first_name': 'Sam', 'last_name': 'Probe', 'email': 'sam-%s@example.invalid' % run_tag,
                           'phone': '+13055550142'}, token=a, expect=(200, 201))
    scid = scontact.get('id') or (scontact.get('contact') or {}).get('id')
    ind_cid = one("SELECT id FROM email_campaigns WHERE tenant_id = %s AND template_code = "
                  "'LIB-delivery-inquiry-to-quote'" % q(a_tid))
    code, e1 = http('POST', '/api/campaigns/%s/enroll' % ind_cid,
                    {'entity_type': 'contact', 'entity_id': scid}, token=a, expect=(200, 201))
    code, e2 = http('POST', '/api/campaigns/%s/enroll' % gen.get('campaign_id'),
                    {'entity_type': 'contact', 'entity_id': scid}, token=a, expect=(200, 201))
    # The industry run for this lead is ACTIVE (its own next step is due later); the GENERAL
    # follow-up is due NOW: it must wait while the industry playbook is following up this person.
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() + interval '1 day' "
         "WHERE campaign_id = %s AND entity_id = %s AND status='active'" % (q(ind_cid), q(scid)))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() "
         "WHERE campaign_id = %s AND entity_id = %s AND status='active'" % (q(gen.get('campaign_id')), q(scid)))
    time.sleep(75)
    gen_sent = one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s "
                   "AND template_data->>'campaign_id' = %s" % (q(a_tid), q(scid), q(gen.get('campaign_id'))))
    gen_enr = one("SELECT status FROM email_campaign_enrollments WHERE campaign_id = %s AND entity_id = %s"
                  % (q(gen.get('campaign_id')), q(scid)))
    check('14.5 the general follow-up WAITS while an industry playbook is following up this lead',
          gen_sent == '0' and gen_enr == 'active', 'general=%s enrol=%s' % (gen_sent, gen_enr))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() "
         "WHERE campaign_id = %s AND entity_id = %s AND status='active'" % (q(ind_cid), q(scid)))
    ind_now = wait_outbound(a_tid, scid, ind_cid, True, 130)
    ind_sent = one("SELECT count(*) FROM outbound_messages WHERE tenant_id = %s AND contact_id = %s "
                   "AND template_data->>'campaign_id' = %s" % (q(a_tid), q(scid), q(ind_cid)))
    check('14.6 the industry follow-up runs (its own message is queued)', int(ind_sent) >= 1,
          'industry=%s (seen %s)' % (ind_sent, ind_now))
    psql("UPDATE email_campaign_enrollments SET status = 'stopped', stop_reason = 'proof' "
         "WHERE campaign_id = %s AND entity_id = %s" % (q(ind_cid), q(scid)))
    psql("UPDATE email_campaign_enrollments SET status = 'active', next_send_at = now() "
         "WHERE campaign_id = %s AND entity_id = %s AND status IN ('stopped')"
         % (q(gen.get('campaign_id')), q(scid)))
    psql("UPDATE email_campaign_enrollments SET next_send_at = now() WHERE campaign_id = %s AND status='active'"
         % q(gen.get('campaign_id')))
    gen_sent2 = wait_outbound(a_tid, scid, gen.get('campaign_id'), True, 140)
    check('14.7 once the industry follow-up ends, the general one goes', gen_sent2 >= 1, 'general=%s' % gen_sent2)

    # ── 15. ISOLATION: one account never sees another's playbooks or installs ────────────────
    code, cat_e = http('GET', '/api/playbook-library/catalog', token=e)
    e_inst = [p['name'] for p in (cat_e.get('playbooks') or []) if p.get('installed')]
    check('15.1 account E does not see account A\'s Courier-pack installs',
          'win-more-delivery-accounts' not in [p['code'] for p in (cat_e.get('playbooks') or []) if p.get('installed')]
          and 'booked-delivery-updates' not in [p['code'] for p in (cat_e.get('playbooks') or []) if p.get('installed')],
          str(e_inst)[:160])
    check('15.2 and the database agrees: A\'s install rows belong to A only',
          one("SELECT count(*) FROM library_installs WHERE playbook_code = 'booked-delivery-updates' "
              "AND tenant_id = %s" % q(a_tid)) == '1'
          and one("SELECT count(*) FROM library_installs WHERE playbook_code = 'booked-delivery-updates' "
                  "AND tenant_id = %s" % q(e_tid)) == '0')
    # admin placing into account C: used C's own answers, changed no other account
    e_insts_before = one("SELECT count(*) FROM library_installs WHERE tenant_id = %s" % q(e_tid))
    code, placed2 = http('POST', '/api/playbook-library/playbooks/order-ready-reminder/install',
                         {'into': c_tid}, token=admin_tok)
    check('15.3 an admin install places the playbook into the named account only, marked added by admin',
          placed2.get('into_account_id') == c_tid and placed2.get('added_by_admin') is True
          and one("SELECT count(*) FROM library_installs WHERE tenant_id = %s AND playbook_code = "
                  "'order-ready-reminder' AND placed_by_admin" % q(c_tid)) == '1'
          and one("SELECT count(*) FROM library_installs WHERE tenant_id = %s" % q(e_tid)) == e_insts_before,
          str(placed2)[:200])
    placed_txt = psql("SELECT coalesce(string_agg(coalesce(subject,'') || ' ' || body, ' '), '') "
                      "FROM email_campaign_steps WHERE campaign_id = %s" % q(placed2.get('campaign_id')))
    check('15.4 the placed copy uses the TARGET account\'s details (not the admin\'s)',
          'Probe Dental Co' in placed_txt and 'Second Probe Co' not in placed_txt, placed_txt[:160])
    check('15.5 no other account was touched',
          one("SELECT count(*) FROM library_installs WHERE tenant_id = %s AND playbook_code = "
              "'order-ready-reminder'" % q(e_tid)) == '0'
          and one("SELECT count(*) FROM library_installs WHERE tenant_id = %s AND playbook_code = "
                  "'order-ready-reminder'" % q(a_tid)) == '0')

    # ── 16. TIER: the free plan cannot install an industry playbook; the tier map is data ─────
    f_tid, f_uid = register_probe(st, 'F', 'probe-f-%s@example.invalid' % run_tag, 'T0A9 Free Co')
    f = mint(f_uid, f_tid, 'owner')
    set_answers(f, 'Free Probe Co', 'courier', 'https://probe.example/f', 'Fay', 'Courier')
    psql("DELETE FROM tenant_plans WHERE tenant_id = %s;" % q(f_tid))
    psql("INSERT INTO tenant_plans (tenant_id, plan_id, status) SELECT %s, id, 'active' FROM plans "
         "WHERE slug = 'free';" % q(f_tid))
    code, fcat = http('GET', '/api/playbook-library/catalog', token=f)
    lk = [p for p in (fcat.get('playbooks') or []) if p['code'] == 'delivery-inquiry-to-quote'][0]
    check('16.1 on the free plan an industry playbook shows as locked with the plan it needs',
          lk.get('locked') is True and 'Starter' in (lk.get('locked_reason') or ''), str(lk.get('locked_reason')))
    code, fref = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/install', {}, token=f,
                      expect=(400, 402, 403, 422))
    check('16.2 the install is refused ON THE SERVER, naming the plan',
          'Starter' in json.dumps(fref), str(fref)[:200])
    code, freepb = http('POST', '/api/playbook-library/playbooks/new-lead-to-booked/install', {}, token=f)
    check('16.3 a free account can still install a free (Any business) playbook', freepb.get('installed') is True)
    code, rep = http('GET', '/api/playbook-library/report', token=f, expect=(402, 403))
    check('16.4 the results report is locked below Professional', code in (402, 403))
    # admin moves one playbook's tier without a release
    code, tier = http('PUT', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/tier',
                      {'min_plan_rank': 0}, token=admin_tok)
    check('16.5 the admin moves a playbook to another tier with no release', tier.get('min_plan_rank') == 0,
          str(tier)[:120])
    code, fref2 = http('POST', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/install', {}, token=f)
    check('16.6 the free account can now install it', fref2.get('installed') is True)
    code, notadm = http('PUT', '/api/playbook-library/playbooks/delivery-inquiry-to-quote/tier',
                        {'min_plan_rank': 1}, token=a, expect=(403,))
    check('16.7 a non-admin cannot move the tier map', code == 403)
    psql("UPDATE library_playbooks SET min_plan_rank = 1 WHERE code = 'delivery-inquiry-to-quote'")

    # ── 17. MCP DOOR offers the library tools ────────────────────────────────────────────────
    # The MCP door is reached with a workspace key (csk_...): mint one for the probe account.
    import uuid as _uuid
    key_tok = 'csk_' + _uuid.uuid4().hex + _uuid.uuid4().hex
    psql("INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) "
         "VALUES (%s, %s, 'probe library mcp', %s, %s, true, 'workspace')"
         % (q(a_tid), q(a_uid), q(hashlib.sha256(key_tok.encode()).hexdigest()), q(key_tok[:12])))
    # tools/list is paginated (50 a page): walk every page, the way a client does.
    tnames_all = []
    cursor = None
    for _page in range(12):
        params = {'cursor': cursor} if cursor else {}
        st_mcp, tools = http('POST', '/api/mcp', {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list',
                                                 'params': params}, token=key_tok, expect=(200,))
        result = tools.get('result') or {}
        tnames_all += [t.get('name') for t in (result.get('tools') or [])]
        cursor = result.get('nextCursor')
        if not cursor:
            break
    libtools = [n for n in tnames_all if n and n.startswith('coreswift_library_')]
    check('17.1 the MCP door lists the library tools (reads + writes)',
          'coreswift_library_catalog' in tnames_all and 'coreswift_library_install_playbook' in tnames_all
          and 'coreswift_library_turn_on_playbook' in tnames_all and len(libtools) >= 16,
          '%s library tools: %s' % (len(libtools), libtools[:4]))
    # one tool actually answers: the catalogue over MCP
    st_call, call = http('POST', '/api/mcp', {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call',
                                              'params': {'name': 'coreswift_library_catalog', 'arguments': {}}},
                         token=key_tok, expect=(200,))
    ctext = json.dumps(call)
    check('17.2 the MCP catalogue tool answers with the 80-playbook library',
          '80' in ctext and '"playbooks"' in ctext and 'Order ready reminder' in ctext.replace(' ', ' '),
          ctext[:160])

    # ── summary ──────────────────────────────────────────────────────────────────────────────
    print('\n%d checks: %d PASS / %d FAIL' % (len(RESULTS), sum(1 for _, ok, _ in RESULTS if ok),
                                              sum(1 for _, ok, _ in RESULTS if not ok)))
    for name, ok, detail in RESULTS:
        if not ok:
            print('  FAILED: %s -- %s' % (name, detail))


def cleanup():
    st = load_state()
    ids = [r for r in psql("SELECT id FROM tenants WHERE probe_harness = %s" % q(HARNESS)).splitlines() if r.strip()]
    if ids and st.get('platform_admin'):
        tok = mint(st['platform_admin'], st['platform_admin_tenant'], 'owner')
        code, resp = http('POST', '/api/admin/tenants/bulk-delete', {'ids': ids}, token=tok,
                          expect=(200, 201, 404))
        print('bulk-delete ->', str(resp)[:240])
    # restore the release gate exactly as it was
    before = st.get('gate_before') or '|'
    who, when = (before.split('|', 1) + [''])[:2]
    psql("UPDATE library_release_gates SET confirmed_by = %s, confirmed_at = %s WHERE gate = 'legal_privacy_review'"
         % (q(who) if who else 'NULL', (q(when) + '::timestamptz') if when else 'NULL'))
    # restore the one shared playbook the update check moved
    lib_before = st.get('lib_before') or ''
    if lib_before:
        parts = lib_before.split('::', 3)
        if len(parts) == 4:
            psql("UPDATE library_playbooks SET version = %s, content_hash = %s, messages = %s::jsonb "
                 "WHERE code = 'fill-a-slow-night'" % (q(parts[1]), q(parts[2]), q(parts[3])))
    print('gate restored ->', one("SELECT coalesce(confirmed_by,'') || '|' || coalesce(confirmed_at::text,'') "
                                  "FROM library_release_gates WHERE gate='legal_privacy_review'"))
    for i in ids:
        left = one("SELECT count(*) FROM tenants WHERE id = %s" % q(i))
        if left != '0':
            print('STILL PRESENT', i, left)
    post = counts()
    print('residue pre=%s post=%s' % (st.get('pre'), post))
    for k, v in (st.get('pre') or {}).items():
        if post.get(k) != v:
            print('RESIDUE DELTA', k, v, '->', post.get(k))


if __name__ == '__main__':
    what = sys.argv[1] if len(sys.argv) > 1 else 'all'
    if what in ('setup', 'all'):
        setup()
    if what in ('run', 'all'):
        run()
    if what in ('cleanup', 'all'):
        cleanup()
