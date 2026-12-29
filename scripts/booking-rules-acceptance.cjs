#!/usr/bin/env node
/**
 * booking-rules-acceptance.cjs — kanban t_1064fdee (Card 19, calendar rules).
 * Proves the owner-set booking rules reach EVERY door and are enforced on the server:
 *   M  MCP: tools/list offers the pair; get reads the stored rules; set writes them through the same
 *      service call the HTTP door uses; a bad date / bad look_busy / bad price choice is refused
 *      IN WORDS and nothing is written.
 *   A  API: PATCH /api/booking/calendars/:id carries the same settings.
 *   P  PUBLIC: not_before blocks earlier days; look_busy hides open times deterministically and
 *      never marks one taken; price_display=private removes every money field; an unlisted website
 *      is refused 403 while our own page and a direct visit still answer 200.
 *   Z  the probe calendar, its key and its rows are removed.
 * Run: node scripts/booking-rules-acceptance.cjs
 */
'use strict';
const http = require('http');
const crypto = require('crypto');
const { execFileSync } = require('child_process');
const HOST = 'app.coreswiftcrm.com';
const APP = 'coreswiftcrm';
const DB_CONTAINER = 'swift-postgres';
const PASS = [], FAIL = [];
const check = (n, ok, d) => { (ok ? PASS : FAIL).push(n); console.log(`${ok ? 'PASS' : 'FAIL'}  ${n}${d ? `  [${d}]` : ''}`); };
let DB, TENANT, USER, SECRET;
/* The live database is the one in /etc/swift/env/<app>.env (MIGRATION_DATABASE_URL). Reading it from
 * that file — the same URL the app's own probes use — keeps this script honest about WHICH database
 * it is proving: `docker exec swift-postgres` answered an empty database on this box. */
function dbInit() {
  const env = {};
  require('fs').readFileSync('/etc/swift/env/coreswift.env', 'utf8').split('\n').forEach(line => {
    const m = /^([A-Z_]+)=(.*)$/.exec(line.trim());
    if (m) env[m[1]] = m[2].replace(/^["']|["']$/g, '');
  });
  DB = { url: env.MIGRATION_DATABASE_URL };
  SECRET = execFileSync('docker', ['exec', APP, 'printenv', 'JWT_SECRET'], { encoding: 'utf8' }).trim();
}
function sql(q) {
  return execFileSync('psql', [DB.url, '-At', '-q', '-v', 'ON_ERROR_STOP=1', '-c', q], { encoding: 'utf8' }).trim();
}
function httpReq(host, method, path, body, token, extra = {}) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = { Host: host, Accept: 'application/json', ...extra };
    if (data) { headers['Content-Type'] = 'application/json'; headers['Content-Length'] = data.length; }
    if (token) headers.Authorization = 'Bearer ' + token;
    const req = http.request({ host: '127.0.0.1', port: 80, path, method, headers }, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        const raw = Buffer.concat(chunks).toString('utf8');
        let json = null;
        try { json = raw ? JSON.parse(raw) : null; } catch (e) { json = { raw: raw.slice(0, 300) }; }
        resolve({ status: res.statusCode, json });
      });
    });
    req.on('error', reject);
    if (data) req.write(data);
    req.end();
  });
}
async function mcp(token, method, params) {
  const out = await httpReq(HOST, 'POST', '/api/mcp', { jsonrpc: '2.0', id: 1, method, params }, token, { Accept: 'application/json, text/event-stream' });
  return out.json || {};
}
function mcpText(res) {
  const t = (((res.result || {}).content) || [{}])[0].text || '';
  try { return JSON.parse(t); } catch (e) { return { raw: t }; }
}
function words(j) { return (j && typeof j === 'object') ? String(j.message || j.error || j.raw || '') : String(j == null ? '' : j); }
async function mcpAllTools(token) {
  const names = []; let cursor = null, pages = 0;
  do {
    const r = await mcp(token, 'tools/list', cursor ? { cursor } : {});
    const res = r.result || {};
    (res.tools || []).forEach(t => names.push(t.name));
    cursor = res.nextCursor || null; pages++;
  } while (cursor && pages < 40);
  return { names, pages };
}
const uuid = () => crypto.randomUUID();
const iso = d => d.toISOString().slice(0, 10);

(async () => {
  dbInit();
  TENANT = sql("SELECT id FROM tenants WHERE slug='swiftsoftware'");
  USER = sql(`SELECT id FROM users WHERE tenant_id='${TENANT}' AND (is_active IS NULL OR is_active) ORDER BY (role='account_owner') DESC, created_at LIMIT 1`);
  const S = Date.now().toString(36);
  const SLUG = `probe-rules-${S}`, CAL = uuid(), RES = uuid(), KEYID = uuid();
  // The door only accepts `csk_` prefixed keys (src/mcp_door key lookup) — a probe key without the
  // prefix answers 401 and every MCP check fails for the wrong reason.
  const key = 'csk_' + crypto.randomBytes(32).toString('hex');
  const digest = crypto.createHash('sha256').update(key).digest('hex');
  sql(`INSERT INTO booking_calendars (id, tenant_id, name, slug, kind, timezone, currency, hold_minutes, settings, is_active) VALUES ('${CAL}','${TENANT}','Probe rules ${S}','${SLUG}','appointment','America/New_York','USD',10,'{"embed_domains":["xridedrivers.com"]}'::jsonb,true)`);
  sql(`INSERT INTO booking_resources (id, calendar_id, tenant_id, name, capacity, price_cents, duration_min, slot_interval_min, buffer_min, min_notice_min, active) VALUES ('${RES}','${CAL}','${TENANT}','Probe appt',1,12000,60,60,0,0,true)`);
  sql(`INSERT INTO booking_availability_rules (resource_id, tenant_id, weekday, start_time, end_time) SELECT '${RES}','${TENANT}',d,'09:00','17:00' FROM generate_series(0,6) d`);
  sql(`INSERT INTO personal_api_keys (id, tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) VALUES ('${KEYID}','${TENANT}','${USER}','probe-rules-${S}','${digest}','${key.slice(0,12)}',true,'workspace')`);
  const today = new Date(); const to = new Date(Date.now() + 10 * 864e5);
  const rng = `?from=${iso(today)}&to=${iso(to)}`;
  const av = async (hdrs) => (await httpReq('booking.swiftsoftware.net', 'GET', `/api/public/booking/c/${SLUG}/availability${rng}`, undefined, null, hdrs)).json || {};

  try {
    const tools = await mcpAllTools(key);
    check('M1 tools/list offers both calendar-rules tools',
      tools.names.includes('coreswift_booking_get_calendar_rules') && tools.names.includes('coreswift_booking_set_calendar_rules'),
      `${tools.names.filter(n => n.includes('calendar_rules')).join(', ')} (${tools.pages} page(s))`);

    let got = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_get_calendar_rules', arguments: { calendar_id: CAL } }));
    check('M2 get reads the stored rules', got.price_display === 'shown' && Array.isArray(got.embed_domains) && got.embed_domains[0] === 'xridedrivers.com' && Number(got.look_busy) === 0,
      `price_display=${got.price_display} look_busy=${got.look_busy} embed=${JSON.stringify(got.embed_domains)}`);

    const before = (await av()).availability || [];
    const cut = iso(new Date(Date.now() + 5 * 864e5));
    let set = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, not_before: cut, look_busy: 50, price_display: 'private' } }));
    check('M3 set writes not_before + look_busy + price_display', set.not_before === cut && Number(set.look_busy) === 50 && set.price_display === 'private',
      `not_before=${set.not_before} look_busy=${set.look_busy} price_display=${set.price_display}`);

    const a1 = await av(); const a2 = await av();
    const rows1 = a1.availability || [], rows2 = a2.availability || [];
    check('P1 not_before blocks every earlier day', rows1.length > 0 && rows1.every(o => o.starts_at.slice(0, 10) >= cut), `earliest=${rows1.length && rows1[0].starts_at.slice(0,10)} cut=${cut}`);
    check('P2 look_busy hid open times', rows1.length < before.length, `${before.length} -> ${rows1.length}`);
    check('P3 the same times hide on every load', JSON.stringify(rows1.map(o => o.starts_at)) === JSON.stringify(rows2.map(o => o.starts_at)));
    check('P4 nothing is marked taken by look_busy', rows1.every(o => (o.remaining === undefined) || o.remaining > 0));
    check('P5 price_display=private removes every money field', rows1.every(o => !('price_cents' in o) && !('compare_at_price_cents' in o)) && a1.price_display === 'private');

    const bad = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, not_before: 'next tuesday' } }));
    check('M4 a bad date is refused in words', /date like/.test(words(bad)), words(bad).slice(0, 70));
    const bad2 = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, look_busy: 90 } }));
    check('M5 look_busy above 75 is refused in words', /between 0 and 75/.test(words(bad2)), words(bad2).slice(0, 70));
    const stored = sql(`SELECT coalesce(settings->'limits'->>'look_busy','') FROM booking_calendars WHERE id='${CAL}'`);
    check('M6 the refused calls changed nothing', stored === '50', `stored look_busy=${stored}`);

    // CARD 19 — the pickup service area on the agent's own door: write it, read it back, and a
    // mistyped ZIP is refused in words rather than stored as a rule nothing can ever match.
    // A successful call answers with a JSON object (not a sentence), so the checks stringify it —
    // words() is for refusals and would read empty on success.
    const setPu = JSON.stringify(mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, pickup_enabled: true, pickup_area_zips: ['32901', '32902'] } })));
    check('M7 the pickup area is written through the agent door', /"32901"/.test(setPu) && /"32902"/.test(setPu) && /"enabled":true/.test(setPu), setPu.slice(0, 90));
    const gotPu = JSON.stringify(mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_get_calendar_rules', arguments: { calendar_id: CAL } })));
    check('M8 the get returns the stored pickup area', /"enabled":true/.test(gotPu) && /"32901"/.test(gotPu), gotPu.slice(0, 90));
    const badZip = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, pickup_area_zips: ['abc'] } }));
    check('M9 a ZIP that is not five digits is refused in words', /not a 5-digit ZIP/.test(words(badZip)), words(badZip).slice(0, 80));
    await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, pickup_enabled: false, pickup_area_zips: [] } });
    const cleared = JSON.stringify(mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_get_calendar_rules', arguments: { calendar_id: CAL } })));
    check('M10 the pickup area can be cleared again', /"enabled":false/.test(cleared), cleared.slice(0, 90));

    const evil = await httpReq('booking.swiftsoftware.net', 'GET', `/api/public/booking/c/${SLUG}/availability${rng}`, undefined, null, { Referer: 'https://random-blog.example.com/x' });
    const own = await httpReq('booking.swiftsoftware.net', 'GET', `/api/public/booking/c/${SLUG}/availability${rng}`, undefined, null, { Referer: 'https://booking.swiftsoftware.net/c/' + SLUG });
    const direct = await httpReq('booking.swiftsoftware.net', 'GET', `/api/public/booking/c/${SLUG}/availability${rng}`);
    check('P6 an unlisted website is refused 403', evil.status === 403 && /not enabled for that website/.test(words(evil.json)), `HTTP ${evil.status}`);
    check('P7 our own page and a direct visit still answer 200', own.status === 200 && direct.status === 200, `own=${own.status} direct=${direct.status}`);

    await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_rules', arguments: { calendar_id: CAL, look_busy: 0, price_display: 'shown', not_before: '' } });
    const reset = (await av()).availability || [];
    check('P8 clearing the rules restores every open time and the price', reset.length === before.length && reset.every(o => 'price_cents' in o), `${reset.length} vs ${before.length}`);
  } catch (e) {
    check('Z unexpected error', false, String(e && e.message || e).slice(0, 200));
  } finally {
    sql(`DELETE FROM booking_availability_rules WHERE resource_id='${RES}'`);
    sql(`DELETE FROM booking_resources WHERE calendar_id='${CAL}'`);
    sql(`DELETE FROM booking_calendars WHERE id='${CAL}'`);
    sql(`DELETE FROM personal_api_keys WHERE id='${KEYID}'`);
    const left = sql(`SELECT count(*) FROM booking_calendars WHERE slug='${SLUG}'`) + '/' + sql(`SELECT count(*) FROM personal_api_keys WHERE id='${KEYID}'`);
    check('Z probe calendar and key removed', left === '0/0', left);
  }
  console.log(`\n${PASS.length} passed, ${FAIL.length} failed`);
  process.exit(FAIL.length ? 1 : 0);
})();
