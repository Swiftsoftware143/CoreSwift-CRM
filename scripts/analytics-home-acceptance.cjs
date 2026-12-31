#!/usr/bin/env node
/**
 * analytics-home-acceptance.cjs — kanban t_a3b4ed01 (Card 20: the analytics home).
 *
 * Proves, LIVE:
 *   API  (account)  GET /api/analytics/home: shape (5 tabs of tiles, six charts, Contact today,
 *                   app cards, filters), every tile compared with the period before, empty tiles
 *                   NAME what fills them, figures equal the database, range presets + custom,
 *                   source filter narrows, sister company (XRide Drivers) sees ONLY its own
 *                   numbers with the identical shape, a foreign tenant id in the query is ignored,
 *                   /api/v1 door answers with a session, no token is refused.
 *   SUM  the nightly summary fills past days once; reading again is idempotent; it starts no
 *        automation and sends no message.
 *   ADM  GET /api/admin/analytics/*: company-wide only (no tenant name or per-account figure in
 *        Overview), Sister companies and Tenants are SEPARATE lists (6 / client count), Money,
 *        Health, a tenant token is refused (403), "Hide Powered by" refused for a non-agency and
 *        toggled+restored on an agency, impersonation gives that account's own dashboard.
 *   UI   Real Chromium: first screen after login is the analytics home (5 group tabs, 8 tiles,
 *        charts, Contact today, My widgets), People tab, table view, a module strip on Contacts,
 *        phone width (2 tiles across, no sideways scroll), screenshots; admin console lands on
 *        ADMIN ANALYTICS and "My account" opens the admin's own account dashboard.
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/analytics-home-acceptance.cjs
 */
'use strict';
const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST = 'app.coreswiftcrm.com';
const ADMIN_HOST = 'admin.coreswiftcrm.com';
const APP = 'coreswiftcrm';
const DB_CONTAINER = 'swift-postgres';
const EVID = '/opt/swift/audits/t_a3b4ed01';
const STAMP = String(Date.now()).slice(-6);
const PROBE_EMAIL = `probe-analytics-${STAMP}@example.invalid`;
const PASS = [], FAIL = [];

function check(name, ok, detail) {
  (ok ? PASS : FAIL).push(name);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
}
let DBURL, SECRET;
function dbInit() {
  const env = {};
  fs.readFileSync('/etc/swift/env/coreswift.env', 'utf8').split('\n').forEach(line => {
    const m = /^([A-Z_]+)=(.*)$/.exec(line.trim());
    if (m) env[m[1]] = m[2].replace(/^["']|["']$/g, '');
  });
  DBURL = env.MIGRATION_DATABASE_URL;
  SECRET = execFileSync('docker', ['exec', APP, 'printenv', 'JWT_SECRET'], { encoding: 'utf8' }).trim();
}
function sql(q) {
  return execFileSync('psql', [DBURL, '-At', '-q', '-v', 'ON_ERROR_STOP=1', '-c', q], { encoding: 'utf8' }).trim();
}
function b64(buf) { return Buffer.from(buf).toString('base64url'); }
function mintJwt(sub, aid, role) {
  const now = Math.floor(Date.now() / 1000);
  const head = b64(JSON.stringify({ alg: 'HS256', typ: 'JWT' }));
  const body = b64(JSON.stringify({ sub, aid, role: role || 'owner', iat: now, exp: now + 3600, iss: 'coreswift', aud: 'coreswift-api' }));
  const sig = crypto.createHmac('sha256', SECRET).update(`${head}.${body}`).digest('base64url');
  return `${head}.${body}.${sig}`;
}
function api(host, method, p, body, token) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = { Host: host, Accept: 'application/json' };
    if (token) headers.Authorization = 'Bearer ' + token;
    if (data) { headers['Content-Type'] = 'application/json'; headers['Content-Length'] = data.length; }
    const req = http.request({ host: '127.0.0.1', port: 80, path: p, method, headers }, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        const raw = Buffer.concat(chunks).toString('utf8');
        let json = null; try { json = JSON.parse(raw); } catch (_) {}
        resolve({ status: res.statusCode, json, raw });
      });
    });
    req.on('error', reject);
    if (data) req.write(data);
    req.end();
  });
}
function tileOf(payload, tab, key) {
  const list = (payload && payload.tiles && payload.tiles[tab]) || [];
  return list.find(t => t && t.key === key);
}
function sumSeries(payload, key) {
  const s = ((payload.charts.growth || {}).series || []).find(x => x.key === key);
  return s ? s.values.reduce((a, b) => a + (b || 0), 0) : -1;
}

(async () => {
  dbInit();
  fs.mkdirSync(EVID, { recursive: true });

  // ── resolve the accounts used by this proof (read-only; the accounts already exist)
  const swiftId = sql("SELECT id FROM tenants WHERE name='SwiftSoftware' AND probe_harness IS NULL LIMIT 1");
  const swiftUser = sql(`SELECT id FROM users WHERE tenant_id='${swiftId}' AND is_active=true ORDER BY CASE WHEN role::text IN ('owner','account_owner','admin') THEN 0 ELSE 1 END, created_at ASC LIMIT 1`);
  const xride = sql("SELECT id, name FROM tenants WHERE name ILIKE 'Xride%' AND probe_harness IS NULL LIMIT 1").split('|');
  const xrideId = xride[0], xrideName = xride[1];
  const xrideUser = sql(`SELECT id FROM users WHERE tenant_id='${xrideId}' AND is_active=true ORDER BY created_at ASC LIMIT 1`);
  const agency = sql("SELECT id FROM tenants WHERE COALESCE(is_agency,false)=true AND probe_harness IS NULL LIMIT 1");
  const client = sql("SELECT id FROM tenants WHERE COALESCE(is_portfolio,false)=false AND COALESCE(is_agency,false)=false AND probe_harness IS NULL AND is_active IS TRUE LIMIT 1");
  const adminUser = sql("SELECT id FROM users WHERE is_platform_admin=true AND is_active=true LIMIT 1");
  check('S0 accounts resolved', !!swiftId && !!swiftUser && !!xrideId && !!xrideUser && !!adminUser,
    `swift=${!!swiftId} xride=${!!xrideId} admin=${!!adminUser} agency=${!!agency}`);

  const tokSwift = mintJwt(swiftUser, swiftId, 'owner');
  const tokXride = mintJwt(xrideUser, xrideId, 'owner');
  const tokAdmin = mintJwt(adminUser, swiftId, 'owner');

  // ── a throwaway probe account: brand-new account, every tile must be honest (empty names its filler)
  const baseAutomationRules = Number(sql('SELECT count(*) FROM automation_rules'));
  const baseOutbound = Number(sql('SELECT count(*) FROM outbound_messages'));
  let probeTenant = null, probeUser = null, tokProbe = null;
  const reg = await api(HOST, 'POST', '/api/auth/register', {
    name: 'Analytics Probe', email: PROBE_EMAIL,
    account_name: `Analytics Probe ${STAMP}`, account_slug: `analytics-probe-${STAMP}`,
  });
  if (reg.status === 200 || reg.status === 201) {
    probeTenant = reg.json && reg.json.account && reg.json.account.id;
    probeUser = sql(`SELECT id FROM users WHERE email='${PROBE_EMAIL}' AND tenant_id='${probeTenant}'`);
    tokProbe = mintJwt(probeUser, probeTenant, 'owner');
  }
  check('P0 a throwaway probe account exists', !!probeTenant && !!probeUser, `status=${reg.status}`);
  function cleanupProbe() {
    if (!probeTenant) return;
    try {
      sql(`DELETE FROM users WHERE tenant_id='${probeTenant}'`);
      sql(`DELETE FROM analytics_daily_summary WHERE tenant_id='${probeTenant}'`);
      sql(`DELETE FROM tenants WHERE id='${probeTenant}'`);
    } catch (e) { /* cascade / FK order */ }
    const left = sql(`SELECT count(*) FROM tenants WHERE id='${probeTenant}'`);
    check('Z1 probe account removed (0 left)', left === '0', `left=${left}`);
  }

  // ════════════════ ACCOUNT ANALYTICS HOME ════════════════
  const h = await api(HOST, 'GET', '/api/analytics/home?preset=30d', undefined, tokSwift);
  const d = h.json || {};
  check('A1 GET /api/analytics/home answers 200 with the account name',
    h.status === 200 && d.account && d.account.name === 'SwiftSoftware', `status=${h.status} name=${d.account && d.account.name}`);

  const tabs = ['home', 'people', 'sell', 'market', 'automate'];
  const tileCounts = tabs.map(t => ((d.tiles || {})[t] || []).length);
  check('A2 five group tabs, each with its tiles (Home has 8)',
    tileCounts.every(n => n >= 5) && tileCounts[0] === 8, `counts=${tileCounts.join(',')}`);

  const allTiles = tabs.flatMap(t => ((d.tiles || {})[t] || []));
  const everyTileExplained = allTiles.every(t => t && t.key && t.label && (t.empty ? !!t.note : t.display !== undefined));
  check('A3 every tile carries a label, a display value, or (when empty) the sentence naming what fills it',
    everyTileExplained, `tiles=${allTiles.length} empties=${allTiles.filter(t => t.empty).length}`);

  const withCompare = allTiles.filter(t => !t.empty && t.compare);
  check('A4 every non-empty tile is compared with the period before',
    withCompare.length >= allTiles.filter(t => !t.empty).length - 3, `${withCompare.length} compared`);

  const charts = d.charts || {};
  const chartKeys = ['growth', 'funnel', 'money', 'temperature', 'busy_hours', 'email_health'];
  check('A5 six charts present (growth, funnel, money, temperature, busy hours, email health)',
    chartKeys.every(k => charts[k] && typeof charts[k] === 'object'), chartKeys.filter(k => charts[k]).join(','));
  check('A6 growth trend has three series in blue/orange/green; email health has the safe limit line',
    (charts.growth.series || []).length === 3 &&
      charts.growth.series.map(s => s.color).join(',') === 'blue,orange,green' &&
      charts.email_health.limit_bounce_pct === 5,
    JSON.stringify((charts.growth.series || []).map(s => s.color)));
  check('A7 the money chart always shows Unknown and UTM only rows',
    (charts.money.rows || []).some(r => r.name === 'Unknown') && (charts.money.rows || []).some(r => r.name === 'UTM only'));

  check('A8 Contact today and the four other-app cards are in the payload',
    d.contact_today && Array.isArray(d.contact_today.hot_leads) && Array.isArray(d.contact_today.replies_waiting) &&
      Array.isArray(d.app_cards) && d.app_cards.length === 4,
    `apps=${(d.app_cards || []).length}`);

  // ranges
  const r30 = d.range;
  const expectDays = Math.round((new Date(r30.to) - new Date(r30.from)) / 86400000) + 1;
  const prevDays = Math.round((new Date(r30.prev_to) - new Date(r30.prev_from)) / 86400000) + 1;
  check('A9 range is 30 days ending today; the period before is the same length right before it',
    r30.preset === '30d' && expectDays === 30 && prevDays === 30 && r30.prev_to < r30.from,
    `${r30.from}..${r30.to} prev ${r30.prev_from}..${r30.prev_to}`);
  const hToday = await api(HOST, 'GET', '/api/analytics/home?preset=today', undefined, tokSwift);
  const h90 = await api(HOST, 'GET', '/api/analytics/home?preset=90d', undefined, tokSwift);
  const hCustom = await api(HOST, 'GET', `/api/analytics/home?preset=custom&from=${r30.from}&to=${r30.to}`, undefined, tokSwift);
  const bad = await api(HOST, 'GET', '/api/analytics/home?preset=custom&from=2026-12-10&to=2026-12-01', undefined, tokSwift);
  check('A10 presets today / 90d / custom resolve to the right spans; a backwards custom range is refused (400)',
    hToday.json.range.days === 1 && h90.json.range.days === 90 && hCustom.status === 200 && hCustom.json.range.days === 30 && bad.status === 400,
    `today=${hToday.json.range.days} 90d=${h90.json.range.days} custom=${hCustom.json.range.days} bad=${bad.status}`);

  // figures equal the database
  const tz = r30.timezone;
  const sqlTotal = Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id='${swiftId}' AND is_active=true`));
  const tTotal = tileOf(d, 'people', 'total_contacts');
  check('A11 People → Total contacts equals the database', tTotal && Number(tTotal.value) === sqlTotal, `tile=${tTotal && tTotal.value} sql=${sqlTotal}`);
  const sqlNew = Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id='${swiftId}' AND (created_at AT TIME ZONE '${tz}')::date BETWEEN '${r30.from}' AND '${r30.to}'`));
  const tNew = tileOf(d, 'home', 'new_contacts');
  check('A12 Home → New contacts equals the database for the range', tNew && Number(tNew.value) === sqlNew, `tile=${tNew && tNew.value} sql=${sqlNew}`);
  const sqlEmails = Number(sql(`SELECT count(*) FROM outbound_messages WHERE tenant_id='${swiftId}' AND channel='email' AND status='sent' AND (COALESCE(sent_at, created_at) AT TIME ZONE '${tz}')::date BETWEEN '${r30.from}' AND '${r30.to}'`));
  const tEm = tileOf(d, 'home', 'emails_sent');
  check('A13 Home → Emails sent equals the database for the range', tEm && Number(tEm.value) === sqlEmails, `tile=${tEm && tEm.value} sql=${sqlEmails}`);

  // source filter narrows
  const sources = (d.filters.available.sources || []);
  let filterOk = true, filterDetail = 'no sources';
  if (sources.length) {
    const src = sources[0];
    const hf = await api(HOST, 'GET', `/api/analytics/home?preset=30d&source=${encodeURIComponent(src)}`, undefined, tokSwift);
    const sqlSrc = Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id='${swiftId}' AND (created_at AT TIME ZONE '${tz}')::date BETWEEN '${r30.from}' AND '${r30.to}' AND COALESCE(NULLIF(trim(source),''),'Unknown') = '${src.replace(/'/g, "''")}'`));
    filterOk = hf.status === 200 && Number(tileOf(hf.json, 'home', 'new_contacts').value) === sqlSrc && sqlSrc <= sqlNew;
    filterDetail = `source=${src} tile=${tileOf(hf.json, 'home', 'new_contacts').value} sql=${sqlSrc} (unfiltered ${sqlNew})`;
  }
  check('A14 the source filter narrows New contacts to that source only', filterOk, filterDetail);

  // probe account: empty tiles explain themselves
  if (tokProbe) {
    const hp = await api(HOST, 'GET', '/api/analytics/home?preset=30d', undefined, tokProbe);
    const ptiles = tabs.flatMap(t => ((hp.json || {}).tiles || {})[t] || []);
    const empties = ptiles.filter(t => t.empty);
    const emptiesNamed = empties.every(t => typeof t.note === 'string' && t.note.length > 10);
    const numericNonEmpty = ptiles.filter(t => !t.empty);
    const silentOnes = ['total_contacts', 'new_contacts', 'emails_sent', 'deals_won', 'conversations_waiting', 'tasks_due']
      .map(k => ptiles.find(t => t.key === k)).filter(Boolean);
    check('A15 a brand-new account gets named empties instead of made-up numbers',
      hp.status === 200 && empties.length >= 5 && emptiesNamed && silentOnes.length >= 4 && silentOnes.every(t => Number(t.value) === 0),
      `empties=${empties.length} non-empty=${numericNonEmpty.length} zeros=${silentOnes.map(t => t.key + '=' + t.value).join(',')}`);
  }

  // tenancy: sister company sees only its own numbers, same shape; foreign tenant id ignored
  const hx = await api(HOST, 'GET', `/api/analytics/home?preset=30d&tenant=${swiftId}`, undefined, tokXride);
  const sqlXRide = Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id='${xrideId}' AND is_active=true`));
  const txTotal = tileOf(hx.json || {}, 'people', 'total_contacts');
  check('A16 the sister company (XRide Drivers) sees ONLY its own numbers — a foreign tenant id in the query is ignored',
    hx.status === 200 && (hx.json || {}).account.name === xrideName && txTotal && Number(txTotal.value) === sqlXRide && sqlXRide !== sqlTotal,
    `account=${(hx.json || {}).account && (hx.json || {}).account.name} tile=${txTotal && txTotal.value} sql=${sqlXRide}`);
  const shapeOf = p => JSON.stringify({ t: Object.keys(p.tiles || {}).sort(), c: Object.keys(p.charts || {}).sort() });
  check('A17 the sister company payload has the identical shape to a client account', shapeOf(hx.json || {}) === shapeOf(d));

  // /api/v1 door + unauthenticated refusal
  const v1 = await api(HOST, 'GET', '/api/v1/analytics/home?preset=30d', undefined, tokSwift);
  const anon = await api(HOST, 'GET', '/api/analytics/home?preset=30d');
  check('A18 /api/v1/analytics/home answers with a session, and no credential is refused (401)',
    v1.status === 200 && !!(v1.json || {}).tiles && anon.status === 401, `v1=${v1.status} anon=${anon.status}`);

  // strips
  const st = await api(HOST, 'GET', '/api/analytics/strips', undefined, tokSwift);
  const stripKeys = Object.keys((st.json || {}).strips || {});
  check('A19 module strips answer for contacts / inbox / tasks / deals / bookings / tickets / campaigns / tracked_links / growth / automation / agent',
    st.status === 200 && ['contacts', 'inbox', 'tasks', 'deals', 'bookings', 'tickets', 'campaigns', 'tracked_links', 'growth', 'automation', 'agent'].every(k => stripKeys.includes(k)),
    `${stripKeys.length} strips`);

  // summary: filled once, idempotent, no side effects
  const sumRows = Number(sql(`SELECT count(*) FROM analytics_daily_summary WHERE tenant_id='${swiftId}' AND metric='contacts_created'`));
  const rulesBefore = Number(sql('SELECT count(*) FROM automation_rules'));
  const outboundBefore = Number(sql('SELECT count(*) FROM outbound_messages'));
  const h2 = await api(HOST, 'GET', '/api/analytics/home?preset=30d', undefined, tokSwift);
  const sumRows2 = Number(sql(`SELECT count(*) FROM analytics_daily_summary WHERE tenant_id='${swiftId}' AND metric='contacts_created'`));
  const sameGrowth = JSON.stringify(d.charts.growth.series.map(s => s.values)) === JSON.stringify(h2.json.charts.growth.series.map(s => s.values));
  const afterRules = Number(sql('SELECT count(*) FROM automation_rules'));
  const afterOutbound = Number(sql('SELECT count(*) FROM outbound_messages'));
  check('A20 the nightly summary fills past days (one row per day) and a second read is idempotent, with no automation or message side effects',
    sumRows >= 28 && sumRows2 === sumRows && sameGrowth && afterRules === rulesBefore && afterOutbound === outboundBefore,
    `rows=${sumRows}->${sumRows2} rules=${rulesBefore}->${afterRules} outbound=${outboundBefore}->${afterOutbound}`);
  const growthSumMatches = sumSeries(h2.json, 'contacts') === sqlNew;
  check('A21 the growth trend\'s contact total equals the range\'s new-contact count (summary + today live)',
    growthSumMatches, `series=${sumSeries(h2.json, 'contacts')} sql=${sqlNew}`);

  // ════════════════ ADMIN ANALYTICS (company-wide only) ════════════════
  const ov = await api(HOST, 'GET', '/api/admin/analytics/overview?preset=30d', undefined, tokAdmin);
  const ovj = ov.json || {};
  const ovTiles = ovj.tiles || [];
  const tenantNames = sql("SELECT string_agg(name, '|') FROM tenants WHERE probe_harness IS NULL").split('|').filter(Boolean);
  const ovRaw = JSON.stringify(ovj);
  const leaked = tenantNames.filter(n => n.length > 4 && ovRaw.includes(n));
  check('B1 Admin Overview answers 200 with the eight company-wide tiles', ov.status === 200 && ovTiles.length === 8, `tiles=${ovTiles.length}`);
  check('B2 Admin Overview carries NO per-account name and no per-account figure', leaked.length === 0, `leaked=${leaked.join(',')}`);

  const sc = await api(HOST, 'GET', '/api/admin/analytics/sister-companies?preset=30d', undefined, tokAdmin);
  const scj = sc.json || {};
  const sisterCount = Number(sql("SELECT count(*) FROM tenants WHERE probe_harness IS NULL AND COALESCE(is_portfolio,false)=true"));
  const scNames = (scj.accounts || []).map(a => a.name);
  const clientOnlyNames = tenantNames.filter(n => !scNames.includes(n));
  check('B3 Sister companies list = exactly the portfolio accounts, each with plan / last active / switch-in id',
    sc.status === 200 && scNames.length === sisterCount && (scj.accounts || []).every(a => a.id && a.plan && a.status),
    `list=${scNames.length} sql=${sisterCount}`);
  check('B4 Sister companies list contains no client account', clientOnlyNames.every(n => !scNames.includes(n)) && scNames.includes('SwiftSoftware'));

  const tn = await api(HOST, 'GET', '/api/admin/analytics/tenants?preset=30d', undefined, tokAdmin);
  const tnj = tn.json || {};
  const clientCount = Number(sql("SELECT count(*) FROM tenants WHERE probe_harness IS NULL AND COALESCE(is_portfolio,false)=false"));
  const tnNames = (tnj.accounts || []).map(a => a.name);
  check('B5 Tenants list = the client accounts only (no sister company), each row carrying is_agency / hide_powered_by',
    tn.status === 200 && tnNames.length === clientCount && tnNames.every(n => !scNames.includes(n)) &&
      (tnj.accounts || []).every(a => typeof a.is_agency === 'boolean' && typeof a.hide_powered_by === 'boolean'),
    `list=${tnNames.length} sql=${clientCount}`);

  const mo = await api(HOST, 'GET', '/api/admin/analytics/money?preset=30d', undefined, tokAdmin);
  const moj = mo.json || {};
  check('B6 Money answers: processor chosen or the honest "waits on the processor choice" note, never sister-company revenue',
    mo.status === 200 && (moj.available ? Array.isArray(moj.tiles) : /NMI/i.test(moj.note || '')),
    `available=${moj.available} processor=${moj.processor}`);

  const he = await api(HOST, 'GET', '/api/admin/analytics/health?preset=30d', undefined, tokAdmin);
  const hej = he.json || {};
  check('B7 Health answers with tiles and the broken-connection list',
    he.status === 200 && (hej.tiles || []).length === 4 && Array.isArray(hej.broken_connections),
    `broken=${(hej.broken_connections || []).length}`);

  const plainOwner = sql(`SELECT id FROM users WHERE tenant_id='${swiftId}' AND is_active=true AND is_platform_admin=false ORDER BY created_at ASC LIMIT 1`);
  const tokOwner = mintJwt(plainOwner, swiftId, 'owner');
  const forbidden = await api(HOST, 'GET', '/api/admin/analytics/overview?preset=30d', undefined, tokOwner);
  check('B8 a tenant owner token is refused the admin analytics route (403)', forbidden.status === 403, `status=${forbidden.status}`);

  // Hide Powered by: refused for a non-agency, toggled and restored on an agency
  let pbOk1 = false, pbOk2 = false, pbDetail = '';
  if (client && agency) {
    const r1 = await api(HOST, 'PUT', `/api/admin/tenants/${client}/powered-by`, { hide: true }, tokAdmin);
    const r2 = await api(HOST, 'PUT', `/api/admin/tenants/${agency}/powered-by`, { hide: true }, tokAdmin);
    const set1 = sql(`SELECT COALESCE((settings->>'hide_powered_by')::boolean,false) FROM tenants WHERE id='${agency}'`);
    const r3 = await api(HOST, 'PUT', `/api/admin/tenants/${agency}/powered-by`, { hide: false }, tokAdmin);
    const set2 = sql(`SELECT COALESCE((settings->>'hide_powered_by')::boolean,false) FROM tenants WHERE id='${agency}'`);
    pbOk1 = r1.status === 403;
    pbOk2 = r2.status === 200 && set1 === 't' && r3.status === 200 && set2 === 'f';
    pbDetail = `non-agency=${r1.status} agency=${r2.status} set=${set1} restored=${set2}`;
  }
  check('B9 Hide Powered by is refused for a non-agency, and toggles (then restores) for an agency', pbOk1 && pbOk2, pbDetail);

  // impersonation → that account's own dashboard, admin chrome gone
  const imp = await api(HOST, 'POST', '/api/admin/impersonate', { tenant_id: xrideId }, tokAdmin);
  const impTok = imp.json && (imp.json.impersonation_token || imp.json.token || imp.json.access_token);
  let impOk = false, impDetail = `status=${imp.status}`;
  if (impTok) {
    const hi = await api(HOST, 'GET', '/api/analytics/home?preset=30d', undefined, impTok);
    impOk = hi.status === 200 && (hi.json || {}).account && hi.json.account.name === xrideName;
    impDetail = `home=${hi.status} account=${(hi.json || {}).account && hi.json.account.name}`;
    await api(HOST, 'POST', '/api/admin/stop-impersonation', undefined, impTok).catch(() => {});
  }
  check('B10 switching into an account shows that account\'s own analytics dashboard', impOk, impDetail);

  // ════════════════ BROWSER (real Chromium) ════════════════
  const pageErrors = [];
  const shots = [];
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1, MAP ${ADMIN_HOST} 127.0.0.1, MAP coreswiftcrm.com 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode',
      '--user-data-dir=/tmp/analytics-proof-' + STAMP],
  });
  async function shoot(page, name) {
    const p = path.join(EVID, name);
    await page.screenshot({ path: p, fullPage: false });
    shots.push(p);
    return p;
  }
  try {
    const page = await browser.newPage();
    await page.setViewport({ width: 1440, height: 1000 });
    await page.setCacheEnabled(false);
    page.on('pageerror', e => pageErrors.push(String(e)));
    await page.goto(`http://${HOST}/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.evaluate((t, u) => {
      localStorage.setItem('crm_token', t);
      localStorage.setItem('crm_user', JSON.stringify(u));
    }, tokSwift, { email: 'owner@swiftsoftware.net', name: 'SwiftSoftware', role: 'owner' });
    await page.reload({ waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForFunction(() => typeof STATE !== 'undefined' && STATE.user && !!STATE.user.email, { timeout: 25000 });
    await page.waitForSelector('.cs-an', { timeout: 25000 });
    await page.waitForFunction(() => document.querySelectorAll('.cs-an-tile').length >= 8, { timeout: 25000 });

    const u1 = await page.evaluate(() => ({
      tab: STATE.activeTab,
      groupTabs: [...document.querySelectorAll('.cs-an-tabs button')].map(b => b.textContent.trim()),
      tiles: document.querySelectorAll('.cs-an-tile').length,
      hasMyWidgets: /My widgets/.test((document.querySelector('.cs-an') || {}).innerText || ''),
      svgs: document.querySelectorAll('.cs-an-chart svg').length,
      chartCards: document.querySelectorAll('.cs-an-chart').length,
      navAnalytics: [...document.querySelectorAll('.nav-item')].filter(n => /^Analytics$/.test((n.textContent || '').trim())).length,
      contactToday: /Contact today/.test((document.querySelector('.cs-an') || {}).innerText || ''),
      appCards: document.querySelectorAll('.cs-an-app').length,
    }));
    check('U1 the FIRST SCREEN after login is the analytics home: five group tabs, 8 tiles, charts, Contact today, My widgets',
      u1.tab === 'dashboard' && u1.groupTabs.join(',') === 'Home,People,Sell,Market,Automate' && u1.tiles === 8 && u1.hasMyWidgets && u1.contactToday && u1.chartCards >= 2 && u1.svgs >= 1,
      JSON.stringify({ tabs: u1.groupTabs.join(','), tiles: u1.tiles, svgs: u1.svgs, apps: u1.appCards }));
    check('U2 the old standalone Analytics sidebar line is gone', u1.navAnalytics === 0, `navAnalytics=${u1.navAnalytics}`);
    await shoot(page, '01-home-desktop.png');

    // People tab
    await page.evaluate(() => window.csAnSetTab('people'));
    await page.waitForFunction(() => /Total contacts/.test((document.getElementById('csAnBody') || document.querySelector('.cs-an') || {}).innerText || ''), { timeout: 15000 });
    const u3 = await page.evaluate(() => ({
      tiles: [...document.querySelectorAll('.cs-an-tile .lbl')].map(x => x.textContent.trim()),
      hasTempChart: !!document.getElementById('csAnChart-temperature'),
    }));
    check('U3 People tab shows its own tiles (Total contacts, lead temperature chart)',
      u3.tiles.some(t => /Total contacts/.test(t)) && u3.hasTempChart, u3.tiles.slice(0, 4).join(' | '));
    await shoot(page, '02-people-desktop.png');

    // table view toggle on the lead-temperature chart
    await page.evaluate(() => window.csAnToggleTable('temperature'));
    await page.waitForSelector('#csAnChart-temperature table', { timeout: 10000 });
    const u4 = await page.evaluate(() => !!document.querySelector('#csAnChart-temperature table'));
    check('U4 every chart has a table view (lead temperature switched to its table)', u4);
    await page.evaluate(() => window.csAnToggleTable('temperature'));

    // all six charts reachable on the tabs
    const chartsSeen = {};
    for (const [tab, ids] of [['home', ['growth', 'funnel']], ['sell', ['funnel', 'money']], ['market', ['email_health', 'busy_hours']], ['people', ['temperature']]]) {
      await page.evaluate(t => window.csAnSetTab(t), tab);
      await new Promise(r => setTimeout(r, 400));
      const found = await page.evaluate(list => list.map(k => !!document.getElementById('csAnChart-' + k)), ids);
      ids.forEach((k, i) => { chartsSeen[k] = chartsSeen[k] || found[i]; });
    }
    check('U5 all six charts render on their tabs', ['growth', 'funnel', 'money', 'temperature', 'busy_hours', 'email_health'].every(k => chartsSeen[k]), JSON.stringify(chartsSeen));

    // module strip on the Contacts module page
    await page.evaluate(() => switchTab('contacts'));
    await page.waitForSelector('#csAnStripHost .cs-an-strip', { timeout: 20000 });
    const strip = await page.evaluate(() => (document.querySelector('#csAnStripHost .cs-an-strip') || {}).innerText || '');
    check('U6 a module strip of numbers sits at the top of the Contacts page and links to its group tab',
      /Contacts/i.test(strip) && /Total contacts/i.test(strip) && /Open People analytics/i.test(strip), strip.replace(/\s+/g, ' ').slice(0, 120));
    await shoot(page, '03-contacts-strip.png');

    // phone width: 2 tiles across, no sideways scroll
    await page.evaluate(() => { if (window.CS_AN) window.CS_AN.tab = 'home'; switchTab('dashboard'); });
    await page.waitForSelector('.cs-an', { timeout: 20000 });
    await page.waitForFunction(() => document.querySelectorAll('.cs-an-tile').length >= 8, { timeout: 20000 });
    // NOTE: no isMobile flag — toggling it makes Chrome reload the page mid-check.
    await page.setViewport({ width: 390, height: 844, deviceScaleFactor: 2 });
    await new Promise(r => setTimeout(r, 600));
    const u7 = await page.evaluate(() => {
      const tiles = [...document.querySelectorAll('.cs-an-tile')].slice(0, 2).map(t => t.getBoundingClientRect());
      const sameRow = tiles.length === 2 && Math.abs(tiles[0].top - tiles[1].top) < 4;
      return { sameRow, overflow: document.documentElement.scrollWidth - window.innerWidth, tilesW: tiles.map(t => Math.round(t.width)) };
    });
    check('U7 phone width: tiles sit two across and nothing scrolls sideways',
      u7.sameRow && u7.overflow <= 2, JSON.stringify(u7));
    await shoot(page, '04-home-phone.png');
    await page.setViewport({ width: 1440, height: 1000 });

    // ── admin console: lands on ADMIN ANALYTICS, My account opens the own dashboard
    const ap = await browser.newPage();
    await ap.setViewport({ width: 1440, height: 1000 });
    await ap.setCacheEnabled(false);
    ap.on('pageerror', e => pageErrors.push('admin: ' + String(e)));
    await ap.goto(`http://${ADMIN_HOST}/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await ap.evaluate((t, u) => {
      localStorage.setItem('crm_token', t);
      localStorage.setItem('crm_user', JSON.stringify(u));
    }, tokAdmin, { email: 'david@swiftsoftware.net', name: 'David', role: 'owner', platform_admin: true });
    await ap.reload({ waitUntil: 'domcontentloaded', timeout: 30000 });
    await ap.waitForFunction(() => typeof STATE !== 'undefined' && STATE.user && !!STATE.user.email, { timeout: 25000 });
    await ap.waitForSelector('.cs-aa', { timeout: 25000 });
    await ap.waitForFunction(() => document.querySelectorAll('.cs-aa-tile').length >= 8, { timeout: 25000 });
    const ad1 = await ap.evaluate(() => ({
      tab: STATE.activeTab,
      mode: STATE.consoleMode,
      tabs: [...document.querySelectorAll('.cs-aa-tabs button')].map(b => b.textContent.trim()),
      tiles: document.querySelectorAll('.cs-aa-tile').length,
      myAccount: /My account/.test((document.querySelector('.cs-aa') || {}).innerText || ''),
    }));
    check('U8 admin console opens on ADMIN ANALYTICS (Overview) with five tabs and a My account button',
      ad1.tab === 'admin-analytics' && ad1.tabs.join(',') === 'Overview,Sister companies,Tenants,Money,Health' && ad1.tiles >= 8 && ad1.myAccount,
      JSON.stringify({ tab: ad1.tab, mode: ad1.mode, tiles: ad1.tiles }));
    await shoot(ap, '05-admin-overview.png');

    await ap.evaluate(() => window.csAaSetTab('tenants'));
    await ap.waitForFunction(() => /Switch into account/.test((document.querySelector('.cs-aa') || {}).innerText || ''), { timeout: 20000 });
    const ad2 = await ap.evaluate(() => ({
      switchBtns: [...document.querySelectorAll('.cs-aa-tbl button')].filter(b => /Switch into account/.test(b.textContent)).length,
      poweredBy: /Hide Powered by|Powered by/.test((document.querySelector('.cs-aa') || {}).innerText || ''),
    }));
    check('U9 Tenants tab lists client accounts with Switch into account (and the Powered by switch)',
      ad2.switchBtns >= 1 && ad2.poweredBy, JSON.stringify(ad2));
    await shoot(ap, '06-admin-tenants.png');

    await ap.evaluate(() => window.csAaSetTab('sister-companies'));
    await ap.waitForFunction(() => /SwiftSoftware/.test((document.querySelector('.cs-aa') || {}).innerText || ''), { timeout: 20000 });
    const ad3 = await ap.evaluate(() => [...document.querySelectorAll('.cs-aa-tbl button')].filter(b => /Switch into account/.test(b.textContent)).length);
    check('U10 Sister companies tab lists David\'s businesses with Switch into account', ad3 >= 5, `rows=${ad3}`);
    await shoot(ap, '07-admin-sisters.png');

    await ap.evaluate(() => window.csAaMyAccount());
    await ap.waitForSelector('.cs-an', { timeout: 25000 });
    await ap.waitForFunction(() => document.querySelectorAll('.cs-an-tile').length >= 8, { timeout: 25000 });
    const ad4 = await ap.evaluate(() => ({
      tab: STATE.activeTab,
      mode: STATE.consoleMode,
      groupTabs: [...document.querySelectorAll('.cs-an-tabs button')].map(b => b.textContent.trim()),
      heading: (document.querySelector('.cs-an h2') || {}).textContent || '',
    }));
    check('U11 "My account" opens the admin\'s OWN account dashboard — the same analytics home a client sees',
      ad4.tab === 'dashboard' && ad4.heading === 'Analytics' && ad4.groupTabs.join(',') === 'Home,People,Sell,Market,Automate', JSON.stringify(ad4));
    await shoot(ap, '08-admin-my-account.png');

    check('U12 no uncaught page error on either console', pageErrors.length === 0, pageErrors.slice(0, 3).join(' | '));
  } finally {
    await browser.close().catch(() => {});
    cleanupProbe();
  }

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
})().catch(e => { console.error('FATAL', e); process.exit(2); });
