#!/usr/bin/env node
/**
 * booking-automation-link-acceptance.cjs — kanban t_1064fdee (Card 19, calendar in the automation
 * dropdown).
 *
 * Proves, live, on a probe calendar in the SwiftSoftware account (removed afterwards):
 *   D  the dropdown: a calendar created here appears in GET automation/calendar-options and on the
 *      MCP door by NAME, with its ID and its booking address (no extra setup).
 *   R  a rule created with SendCalendarLink + calendar_id sends an email naming the calendar and
 *      carrying its booking address; the address is TRACKED per recipient (a tracked link row for
 *      that destination exists after the send).
 *   N  renaming the calendar + its address AFTER the rule was saved: the next email carries the
 *      NEW name and NEW address — the rule stored the ID, never the URL.
 *   P  switching the calendar OFF parks the automation (is_active=false + paused_reason) and sends
 *      NOTHING, with a task for the owner — never a dead link.
 *   B  booking through the public page: the contact gets the calendar's TWO capture tags and a
 *      sales stop is recorded; an AppointmentBooked rule limited to ANOTHER calendar does not fire
 *      while an unfiltered one does; a BookingCanceled rule for THIS calendar fires on cancel and
 *      one limited to another calendar does not.
 *   Z  probe rows removed (0 left).
 * Run: node scripts/booking-automation-link-acceptance.cjs
 */
'use strict';
const http = require('http');
const crypto = require('crypto');
const { execFileSync } = require('child_process');
const HOST = 'app.coreswiftcrm.com';
const BOOK_HOST = 'booking.swiftsoftware.net';
const APP = 'coreswiftcrm';
const PASS = [], FAIL = [];
const check = (n, ok, d) => { (ok ? PASS : FAIL).push(n); console.log(`${ok ? 'PASS' : 'FAIL'}  ${n}${d ? `  [${d}]` : ''}`); };
let DB, TENANT, USER, SECRET;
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
const sleep = ms => new Promise(r => setTimeout(r, ms));
const uuid = () => crypto.randomUUID();
const iso = d => d.toISOString().slice(0, 10);

(async () => {
  dbInit();
  TENANT = sql("SELECT id FROM tenants WHERE slug='swiftsoftware'");
  USER = sql(`SELECT id FROM users WHERE tenant_id='${TENANT}' AND (is_active IS NULL OR is_active) ORDER BY (role='account_owner') DESC, created_at LIMIT 1`);
  const S = Date.now().toString(36);
  const SLUG = `probe-auto-${S}`, SLUG2 = `probe-auto2-${S}`, CAL = uuid(), RES = uuid(), KEYID = uuid();
  const T1 = uuid(), T2 = uuid(), T3 = uuid(), T4 = uuid(), T5 = uuid();
  const C1 = uuid(), C2 = uuid(), C3 = uuid(), C4 = uuid();
  const key = 'csk_' + crypto.randomBytes(32).toString('hex');
  const digest = crypto.createHash('sha256').update(key).digest('hex');
  const CALNAME = `Probe automation ${S}`;
  const OTHER = sql(`SELECT id FROM booking_calendars WHERE tenant_id='${TENANT}' AND id<>'${CAL}' ORDER BY created_at LIMIT 1`);

  sql(`INSERT INTO booking_calendars (id, tenant_id, name, slug, kind, timezone, currency, hold_minutes, settings, is_active) VALUES ('${CAL}','${TENANT}','${CALNAME}','${SLUG}','appointment','America/New_York','USD',10,'{}'::jsonb,true)`);
  sql(`INSERT INTO booking_resources (id, calendar_id, tenant_id, name, capacity, price_cents, duration_min, slot_interval_min, buffer_min, min_notice_min, active) VALUES ('${RES}','${CAL}','${TENANT}','Probe appt',1,12000,60,60,0,0,true)`);
  sql(`INSERT INTO booking_availability_rules (resource_id, tenant_id, weekday, start_time, end_time) SELECT '${RES}','${TENANT}',d,'09:00','17:00' FROM generate_series(0,6) d`);
  sql(`INSERT INTO booking_calendar_capture_tags (id, tenant_id, calendar_id, template) VALUES ('${uuid()}','${TENANT}','${CAL}','probe-auto-booked-${S}'),('${uuid()}','${TENANT}','${CAL}','probe-auto-cal-${S}')`);
  for (const [id, name] of [[T1, `probe-auto-trig-${S}`], [T2, `probe-auto-cancel-${S}`], [T3, `probe-auto-other-${S}`], [T4, `probe-auto-booked-other-${S}`], [T5, `probe-auto-booked-any-${S}`]]) {
    sql(`INSERT INTO tags (id, tenant_id, name, is_active, is_system) VALUES ('${id}','${TENANT}','${name}',true,false)`);
  }
  for (const [id, n] of [[C1, 1], [C2, 2], [C3, 3], [C4, 4]]) {
    sql(`INSERT INTO contacts (id, tenant_id, first_name, last_name, email, sms_opt_in) VALUES ('${id}','${TENANT}','Probe${n}','Auto${S}','probe-auto-c${n}-${S}@example.invalid',false)`);
  }
  sql(`INSERT INTO personal_api_keys (id, tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) VALUES ('${KEYID}','${TENANT}','${USER}','probe-auto-${S}','${digest}','${key.slice(0, 12)}',true,'workspace')`);

  const ruleIds = [];
  const newRule = async (body) => {
    const r = await mcp(key, 'tools/call', { name: 'coreswift_create_automation_rule', arguments: body });
    const j = mcpText(r);
    if (j && j.id) ruleIds.push(j.id);
    return j;
  };
  const assignTag = async (tag, contact) => mcpText(await mcp(key, 'tools/call', { name: 'coreswift_assign_tag', arguments: { tag_id: tag, entity_type: 'contact', entity_id: contact } }));
  const outboundFor = contact => sql(`SELECT coalesce(string_agg(subject || ' | ' || body, ' ~~ '),'') FROM outbound_messages WHERE tenant_id='${TENANT}' AND contact_id='${contact}'`);
  const hasTag = (contact, tag) => sql(`SELECT count(*) FROM tag_assignments WHERE tenant_id='${TENANT}' AND entity_type='contact' AND entity_id='${contact}' AND tag_id='${tag}'`) === '1';
  const waitOutbound = async (contact) => {
    for (let i = 0; i < 25; i++) {
      const o = outboundFor(contact);
      if (o) return o;
      await sleep(2000);
    }
    return '';
  };

  try {
    const tools = await mcpAllTools(key);
    check('D0 tools/list offers the calendar dropdown tool', tools.names.includes('coreswift_list_automation_calendar_options'), `${tools.names.filter(n => n.includes('calendar_options')).join(', ')}`);

    const opts = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_list_automation_calendar_options', arguments: {} }));
    const row = (opts.calendars || []).find(c => c.id === CAL);
    check('D1 a calendar created a moment ago is in the dropdown by name, with its ID and booking address',
      !!row && row.name === CALNAME && row.is_active === true && String(row.public_url || '').includes(`/book/${SLUG}`),
      row ? `${row.name} -> ${row.public_url}` : JSON.stringify(opts).slice(0, 120));

    // ── R: refused when no calendar / a calendar not on this account ──────────────────────────
    const noCal = await newRule({ name: `probe-auto-nocal-${S}`, automation_type: 'custom', trigger_type: 'TagAdded', trigger_config: { tag_id: T1 }, action_type: 'SendCalendarLink', action_config: {}, is_active: true });
    check('R1 a booking-link rule with no calendar is refused in words', /calendar/.test(words(noCal)), words(noCal).slice(0, 80));
    const badCal = await newRule({ name: `probe-auto-badcal-${S}`, automation_type: 'custom', trigger_type: 'TagAdded', trigger_config: { tag_id: T1 }, action_type: 'SendCalendarLink', action_config: { calendar_id: uuid() }, is_active: true });
    check('R2 a calendar that is not on this account is refused in words', /does not name one of this account/.test(words(badCal)), words(badCal).slice(0, 90));

    // ── R: the rule, by ID ────────────────────────────────────────────────────────────────────
    const r1 = await newRule({
      name: `probe-auto-link-${S}`, automation_type: 'custom',
      trigger_type: 'TagAdded', trigger_config: { tag_id: T1 },
      action_type: 'SendCalendarLink',
      action_config: { calendar_id: CAL, channel: 'email', subject: `Book ${S}`, body: 'Hi {{first_name}}, book {{calendar.name}} here: {{business.calendar_link}}' },
      is_active: true,
    });
    check('R3 the rule saved with the calendar ID', r1 && r1.id && r1.action_config && r1.action_config.calendar_id === CAL, r1 && r1.id ? `rule ${r1.id}` : words(r1).slice(0, 100));

    await assignTag(T1, C1);
    const mail1 = await waitOutbound(C1);
    check('R4 the contact was emailed: calendar named and its booking address in the message',
      mail1.includes(CALNAME) && mail1.includes(SLUG), mail1.slice(0, 160).replace(/\n/g, ' '));
    const tracked = sql(`SELECT count(*) FROM tracked_links WHERE tenant_id='${TENANT}' AND target_url LIKE '%/book/${SLUG}'`);
    check('R5 the booking address was TRACKED for that recipient (a tracked link row exists)', Number(tracked) >= 1, `tracked_links=${tracked}`);

    // ── N: renamed + re-addressed AFTER the rule was saved ──────────────────────────────────
    const NEWNAME = `Probe automation renamed ${S}`;
    sql(`UPDATE booking_calendars SET name='${NEWNAME}', slug='${SLUG2}' WHERE id='${CAL}'`);
    await assignTag(T1, C2);
    const mail2 = await waitOutbound(C2);
    check('N1 the next email carries the NEW name and NEW address — the rule stored the ID, never the URL',
      mail2.includes(NEWNAME) && mail2.includes(SLUG2) && !mail2.includes(`/book/${SLUG}\n`) && !mail2.includes(`/book/${SLUG} `),
      mail2.slice(0, 160).replace(/\n/g, ' '));

    // ── P: calendar switched off → parked, nothing sent ─────────────────────────────────────
    sql(`UPDATE booking_calendars SET is_active=false WHERE id='${CAL}'`);
    await assignTag(T1, C3);
    let paused = null;
    for (let i = 0; i < 15; i++) {
      paused = sql(`SELECT is_active || '|' || COALESCE(paused_reason,'') FROM automation_rules WHERE id='${r1.id}'`);
      if (paused.startsWith('false|') && paused.length > 6) break;
      await sleep(2000);
    }
    check('P1 the automation is PARKED with the reason in words', paused.startsWith('false|') && /switched off/.test(paused), paused.slice(0, 120));
    await sleep(1500);
    check('P2 nothing was sent to the third contact', outboundFor(C3) === '', outboundFor(C3).slice(0, 80));
    const task = sql(`SELECT count(*) FROM tasks WHERE tenant_id='${TENANT}' AND title = 'Automation paused: probe-auto-link-${S}'`);
    check('P3 the owner got a task to fix it', Number(task) === 1, `tasks=${task}`);

    // ── B: booking the calendar — both tags, sales stop, calendar-filtered triggers ─────────
    sql(`UPDATE booking_calendars SET is_active=true WHERE id='${CAL}'`);
    ruleIds.push();
    const r2 = await newRule({ name: `probe-auto-cancel-this-${S}`, automation_type: 'custom', trigger_type: 'BookingCanceled', trigger_config: { calendar_id: CAL }, action_type: 'AddTag', action_config: { tag_id: T2 }, is_active: true });
    const r3 = await newRule({ name: `probe-auto-cancel-other-${S}`, automation_type: 'custom', trigger_type: 'BookingCanceled', trigger_config: { calendar_id: OTHER }, action_type: 'AddTag', action_config: { tag_id: T3 }, is_active: true });
    const r4 = await newRule({ name: `probe-auto-book-other-${S}`, automation_type: 'custom', trigger_type: 'AppointmentBooked', trigger_config: { calendar_id: OTHER }, action_type: 'AddTag', action_config: { tag_id: T4 }, is_active: true });
    const r5 = await newRule({ name: `probe-auto-book-any-${S}`, automation_type: 'custom', trigger_type: 'AppointmentBooked', trigger_config: {}, action_type: 'AddTag', action_config: { tag_id: T5 }, is_active: true });
    check('B0 the booking-trigger rules saved', r2.id && r3.id && r4.id && r5.id, `${[r2, r3, r4, r5].map(x => x.id ? 'ok' : words(x).slice(0, 40)).join(',')}`);

    const today = iso(new Date());
    const to = iso(new Date(Date.now() + 10 * 864e5));
    const av = await httpReq(BOOK_HOST, 'GET', `/api/public/booking/c/${SLUG2}/availability?from=${today}&to=${to}`, undefined, null);
    const open = ((av.json || {}).availability || [])[0];
    check('B1 the probe calendar offers a time to book', av.status === 200 && !!open, av.status + ' opens=' + ((av.json || {}).availability || []).length);
    const order = await httpReq(BOOK_HOST, 'POST', `/api/public/booking/c/${SLUG2}/orders`, {
      customer_name: `Probe4 Auto${S}`, customer_email: `probe-auto-c4-${S}@example.invalid`,
      items: [{ resource_id: RES, starts_at: open && open.starts_at, quantity: 1 }],
    }, null);
    const ORDER_ID = order.json && (order.json.order || {}).id;
    check('B2 the booking was placed from the public page', order.status === 201 && !!ORDER_ID, `${order.status} order=${ORDER_ID}`);

    const contactId = sql(`SELECT id FROM contacts WHERE tenant_id='${TENANT}' AND email='probe-auto-c4-${S}@example.invalid'`);
    const tagsOn = n => sql(`SELECT count(*) FROM tag_assignments a JOIN tags t ON t.id=a.tag_id WHERE a.tenant_id='${TENANT}' AND a.entity_type='contact' AND a.entity_id='${contactId}' AND t.name='${n}'`);
    check('B3 the contact got BOTH capture tags from the calendar', tagsOn(`probe-auto-booked-${S}`) === '1' && tagsOn(`probe-auto-cal-${S}`) === '1',
      `booked=${tagsOn(`probe-auto-booked-${S}`)} cal=${tagsOn(`probe-auto-cal-${S}`)}`);
    const stop = sql(`SELECT count(*) FROM automation_stops WHERE tenant_id='${TENANT}' AND contact_id='${contactId}' AND source='booking'`);
    check('B4 a sales stop is recorded for the new customer (no more sales messages)', Number(stop) >= 1, `automation_stops=${stop}`);

    // AppointmentBooked: any-calendar rule fires; the other-calendar rule does not.
    let b5 = '0', b4 = '0';
    for (let i = 0; i < 15; i++) {
      b5 = tagsOn(`probe-auto-booked-any-${S}`);
      b4 = tagsOn(`probe-auto-booked-other-${S}`);
      if (b5 === '1') break;
      await sleep(2000);
    }
    check('B5 AppointmentBooked with no calendar filter fires on this booking', b5 === '1', `any=${b5}`);
    check('B6 AppointmentBooked limited to ANOTHER calendar does not fire here', b4 === '0', `other=${b4}`);

    // BookingCanceled: cancel the order through its manage link.
    const mtok = sql(`SELECT manage_token FROM booking_orders WHERE id='${ORDER_ID}'`);
    const cancel = await httpReq(BOOK_HOST, 'POST', `/api/public/booking/manage/${mtok}/cancel`, {}, null);
    check('B7 the customer cancelled through the manage link', cancel.status === 200 || cancel.status === 201, `status=${cancel.status}`);
    let c2 = '0', c3 = '0';
    for (let i = 0; i < 15; i++) {
      c2 = tagsOn(`probe-auto-cancel-${S}`);
      c3 = tagsOn(`probe-auto-other-${S}`);
      if (c2 === '1') break;
      await sleep(2000);
    }
    check('B8 BookingCanceled fires for THIS calendar', c2 === '1', `this=${c2}`);
    check('B9 BookingCanceled limited to another calendar does not fire here', c3 === '0', `other=${c3}`);
  } catch (e) {
    check('Z0 the run finished without an unexpected error', false, String((e && e.message) || e).slice(0, 200));
  } finally {
    // ── Z: remove every probe row ──────────────────────────────────────────────────────────
    try {
      for (const id of ruleIds) if (id) sql(`DELETE FROM automation_rules WHERE id='${id}'`);
      sql(`DELETE FROM automation_rules WHERE tenant_id='${TENANT}' AND name LIKE 'probe-auto-%${S}%'`);
      sql(`DELETE FROM tasks WHERE tenant_id='${TENANT}' AND title LIKE '%probe-auto-link-${S}%'`);
      sql(`DELETE FROM outbound_messages WHERE tenant_id='${TENANT}' AND contact_id IN ('${C1}','${C2}','${C3}','${C4}')`);
      sql(`DELETE FROM automation_entries WHERE tenant_id='${TENANT}' AND contact_id IN ('${C1}','${C2}','${C3}','${C4}')`);
      sql(`DELETE FROM automation_stops WHERE tenant_id='${TENANT}' AND contact_id IN ('${C1}','${C2}','${C3}','${C4}')`);
      sql(`DELETE FROM tracked_links WHERE tenant_id='${TENANT}' AND (target_url LIKE '%/book/${SLUG}%' OR target_url LIKE '%/book/${SLUG2}%')`);
      sql(`DELETE FROM contacts WHERE tenant_id='${TENANT}' AND id IN ('${C1}','${C2}','${C3}','${C4}')`);
      sql(`DELETE FROM tags WHERE tenant_id='${TENANT}' AND id IN ('${T1}','${T2}','${T3}','${T4}','${T5}')`);
      sql(`DELETE FROM booking_calendars WHERE id='${CAL}'`);
      sql(`DELETE FROM personal_api_keys WHERE id='${KEYID}'`);
      const left = [
        sql(`SELECT count(*) FROM booking_calendars WHERE slug IN ('${SLUG}','${SLUG2}')`),
        sql(`SELECT count(*) FROM automation_rules WHERE name LIKE 'probe-auto-%${S}%'`),
        sql(`SELECT count(*) FROM contacts WHERE email LIKE 'probe-auto-%-${S}@example.invalid'`),
        sql(`SELECT count(*) FROM personal_api_keys WHERE id='${KEYID}'`),
        sql(`SELECT count(*) FROM tags WHERE name LIKE 'probe-auto-%-${S}'`),
      ].join('/');
      check('Z1 probe rows removed (calendars/rules/contacts/keys/tags)', left === '0/0/0/0/0', left);
    } catch (e) {
      check('Z1 probe cleanup', false, String((e && e.message) || e).slice(0, 200));
    }
    console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
    process.exit(FAIL.length ? 1 : 0);
  }
})();
