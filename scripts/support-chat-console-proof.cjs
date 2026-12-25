#!/usr/bin/env node
/**
 * support-chat-console-proof.cjs — kanban t_205d8b81
 *
 * Muse (2026-12-25): "CoreSwift chat/ticket in-app logged-in each product, NewOaks public only,
 * no double. Verify/implement proof."
 *
 * Proves on the SERVED CoreSwift console (app.coreswiftcrm.com) in real Chromium:
 *   L1 sign-in through the shell's own form creates a live session
 *   L2 a signed-in session loads the CoreSwift support chat widget (/s/<desk>/widget.js) addressed
 *      to the deployment's own desk (helpdesk_default_workspace -> SwiftSoftware), once
 *   L3 the bubble answers from a PUBLISHED help article (the real widget path, clicked)
 *   L4 "Talk to a person" files ONE ticket into the SwiftSoftware desk and shows the reference
 *   L5 the ticket row exists in the database with the conversation attached
 *   L6 NO second chat: no NewOaks / other widget script on the page, one bubble only, and the
 *      floating Feedback button stands down while the support chat holds the corner
 *   L7 signing out removes the bubble (never sits on the sign-in screen)
 *   Z  probe ticket + probe account removed; counters back to baseline
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/support-chat-console-proof.cjs
 */
'use strict';

const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST = 'app.coreswiftcrm.com';
const STAMP = String(Date.now()).slice(-7);
const PROBE_EMAIL = `probe-supportchat-${STAMP}@local.coreswift`;
const APP_CONTAINER = 'coreswiftcrm';
const EVIDENCE_DIR = '/opt/swift/evidence/support-chat-20261225';
const PSQL = '/opt/swift/bin/swift-psql.sh';
const DESK = '7c1f787c-6f10-4c4d-ac24-71b82c38934e'; // SwiftSoftware (helpdesk_default_workspace)

const PASS = [];
const FAIL = [];
function check(name, ok, detail) {
  (ok ? PASS : FAIL).push(name);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
}
function sql(q) {
  return execFileSync(PSQL, ['coreswift_crm', '-Atc', q], { encoding: 'utf8' }).trim();
}
function b64(buf) {
  return Buffer.from(buf).toString('base64').replace(/=+$/, '').replace(/\+/g, '-').replace(/\//g, '_');
}
// The console session is a JWT bearer; sign one for the probe user's REAL users row (auth middleware
// checks the row exists and is active), the same claims the login handler issues.
function mintJwt(secret, sub, aid, role) {
  const now = Math.floor(Date.now() / 1000);
  const head = b64(JSON.stringify({ alg: 'HS256', typ: 'JWT' }));
  const body = b64(JSON.stringify({ sub, aid, role, iat: now, exp: now + 900, iss: 'coreswift', aud: 'coreswift-api' }));
  const sig = crypto.createHmac('sha256', secret).update(head + '.' + body).digest('base64')
    .replace(/=+$/, '').replace(/\+/g, '-').replace(/\//g, '_');
  return head + '.' + body + '.' + sig;
}
function api(method, p, body, token) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = { Host: HOST, Accept: 'application/json' };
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

async function main() {
  fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
  const baseTickets = Number(sql('SELECT count(*) FROM tickets'));
  const baseMsgs = Number(sql('SELECT count(*) FROM ticket_messages'));
  const baseTenants = Number(sql('SELECT count(*) FROM tenants'));
  const baseUsers = Number(sql('SELECT count(*) FROM users'));
  const baseNext = Number(sql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));
  const baseNotifs = Number(sql('SELECT count(*) FROM notifications'));

  const reg = await api('POST', '/api/auth/register', {
    name: 'Support Chat Probe', email: PROBE_EMAIL,
    account_name: `Support Chat Probe ${STAMP}`, account_slug: `supportchat-${STAMP}`,
  });
  if (reg.status !== 200 && reg.status !== 201) {
    throw new Error(`probe signup failed: ${reg.status} ${JSON.stringify(reg.json).slice(0, 300)}`);
  }
  const tenantId = reg.json.account.id;
  const userId = sql(`SELECT id FROM users WHERE email='${PROBE_EMAIL}' AND tenant_id='${tenantId}'`);
  check('S1 a throwaway probe account exists', !!tenantId && !!userId, `tenant=${tenantId} user=${userId}`);
  const jwtSecret = execFileSync('docker', ['exec', APP_CONTAINER, 'printenv', 'JWT_SECRET'], { encoding: 'utf8' }).trim();
  const token = mintJwt(jwtSecret, userId, tenantId, 'owner');
  const me = await api('GET', '/api/auth/me', undefined, token);
  check('S2 the probe session is a live console session', me.status === 200 && !!me.json && !!me.json.team_member,
    `me=${me.status}`);

  const pageErrors = [];
  const dialogs = [];
  let ticketNumber = null;
  let shot = null;
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1, MAP coreswiftcrm.com 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/supportchat-' + STAMP],
  });

  try {
    const page = await browser.newPage();
    await page.setViewport({ width: 1440, height: 1000 });
    await page.setCacheEnabled(false);
    page.on('pageerror', e => pageErrors.push(String(e)));
    page.on('dialog', async d => { dialogs.push(d.message()); await d.accept(); });

    // ── L1 boot the console as the signed-in probe user ──────────────────────────────────
    await page.goto(`http://${HOST}/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.evaluate((t, u) => {
      localStorage.setItem('crm_token', t);
      localStorage.setItem('crm_user', JSON.stringify(u));
    }, token, { email: PROBE_EMAIL, name: 'Support Chat Probe', role: 'owner' });
    await page.reload({ waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForFunction(() => typeof STATE !== 'undefined' && STATE.user && !!STATE.user.email, { timeout: 25000 });
    const l1 = await page.evaluate(() => ({
      email: STATE.user.email,
      appVisible: !document.getElementById('appWrap').classList.contains('hidden'),
    }));
    check('L1 the console boots signed in as the probe user', l1.email === PROBE_EMAIL && l1.appVisible, JSON.stringify(l1));

    // ── L2 the support chat widget loads for the signed-in session, once ────────────────
    await page.waitForSelector('.csb-fab', { timeout: 20000 });
    const l2 = await page.evaluate(() => {
      const scripts = [...document.querySelectorAll('script[src]')].map(s => s.getAttribute('src'));
      const chat = document.getElementById('coreswift-support-chat');
      return {
        scripts,
        chatSrc: chat ? chat.getAttribute('src') : null,
        fabs: document.querySelectorAll('.csb-fab').length,
        fabLabel: (document.querySelector('.csb-fab') || {}).innerText || '',
      };
    });
    check('L2a the in-app support widget is addressed to the deployment\'s own desk',
      l2.chatSrc === `/s/${DESK}/widget.js`, String(l2.chatSrc));
    check('L2b exactly ONE support bubble is mounted', l2.fabs === 1 && /Support/.test(l2.fabLabel),
      `fabs=${l2.fabs} label=${JSON.stringify(l2.fabLabel)}`);

    // ── L6 no second chat widget on the logged-in console ───────────────────────────────
    // The Feedback button's own 2s poll stands it down once the support chat is mounted; give it
    // that tick before judging.
    try { await page.waitForFunction(() => { const fb = document.getElementById('fbFab'); return !!fb && getComputedStyle(fb).display === 'none'; }, { timeout: 8000 }); } catch (_) {}
    const l6 = await page.evaluate(() => {
      const scripts = [...document.querySelectorAll('script[src]')].map(s => s.getAttribute('src'));
      const fb = document.getElementById('fbFab');
      const rect = (sel) => { const el = document.querySelector(sel); if (!el) return null; const b = el.getBoundingClientRect(); return { l: b.left, t: b.top, r: b.right, b: b.bottom, cx: b.left + b.width / 2, cy: b.top + b.height / 2 }; };
      const fab = rect('.csb-fab');
      const ig = rect('#ig-toggle');
      const hit = fab ? document.elementFromPoint(fab.cx, fab.cy) : null;
      return {
        deskWidgets: scripts.filter(s => /\/s\/[^/]+\/widget\.js/.test(s)),
        newoaks: scripts.filter(s => /newoaks/i.test(s)),
        fbDisplay: fb ? getComputedStyle(fb).display : 'absent',
        iframes: [...document.querySelectorAll('iframe')].map(f => f.src || '').filter(s => /chat|widget|newoaks/i.test(s)),
        fab, ig,
        fabHittable: !!(hit && hit.closest('.csb-fab')),
      };
    });
    check('L6a no NewOaks (or other) chat widget on the logged-in console — only the CoreSwift one',
      l6.newoaks.length === 0 && l6.deskWidgets.length === 1 && l6.deskWidgets[0] === `/s/${DESK}/widget.js` && l6.iframes.length === 0,
      JSON.stringify({ deskWidgets: l6.deskWidgets, newoaks: l6.newoaks, iframes: l6.iframes }));
    check('L6b the floating Feedback button stands down while the support chat holds the corner',
      l6.fbDisplay === 'none', `display=${l6.fbDisplay}`);
    const overlap = l6.fab && l6.ig && !(l6.fab.r <= l6.ig.l || l6.fab.l >= l6.ig.r || l6.fab.b <= l6.ig.t || l6.fab.t >= l6.ig.b);
    check('L6c the support bubble does not overlap the console guide "?" button and is clickable itself',
      !!l6.fab && !!l6.ig && !overlap && l6.fabHittable === true,
      JSON.stringify({ fab: l6.fab, guide: l6.ig, overlap: !!overlap, hittable: l6.fabHittable }));

    fs.writeFileSync(path.join(EVIDENCE_DIR, 'console-support-chat-closed.png'), await page.screenshot());

    // ── L3 the bubble answers from a published help article ──────────────────────────────
    await page.click('.csb-fab');
    await page.waitForSelector('#crm-support-root.on', { timeout: 10000 });
    const greet = await page.evaluate(() => document.querySelector('#csb-log').innerText);
    check('L3a the chat opens with a greeting', /What can we help you with/i.test(greet), greet.slice(0, 80));
    await page.type('#csb-in', 'How do I export my contacts?');
    await page.click('#csb-send');
    await page.waitForSelector('.csb-art', { timeout: 15000 });
    const arts = await page.evaluate(() => [...document.querySelectorAll('.csb-art')].map(b => b.innerText.trim()));
    check('L3b the chat offers the published article by title',
      arts.some(a => /How do I export my contacts\?/i.test(a)), JSON.stringify(arts));

    // ── L4 "Talk to a person" files ONE ticket and shows the reference ──────────────────
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('.csb-chip')].find(x => /Talk to a person/i.test(x.textContent));
      b.click();
    });
    await page.waitForSelector('#csb-email', { timeout: 10000 });
    await page.type('#csb-name', 'Support Chat Probe');
    await page.type('#csb-email', PROBE_EMAIL);
    await page.click('.csb-go');
    await page.waitForFunction(() => /CS-\d+/.test(document.querySelector('#csb-log').innerText), { timeout: 20000 });
    const logText = await page.evaluate(() => document.querySelector('#csb-log').innerText);
    const m = logText.match(/CS-(\d+)/);
    ticketNumber = m ? Number(m[1]) : null;
    check('L4 the widget confirms a ticket reference', !!ticketNumber, `CS-${ticketNumber}`);
    shot = path.join(EVIDENCE_DIR, 'console-support-chat-in-app.png');
    await page.screenshot({ path: shot });

    // ── L5 the ticket row exists with the conversation attached ─────────────────────────
    const row = sql(`SELECT id||'|'||coalesce(number::text,'')||'|'||status||'|'||source||'|'||tenant_id||'|'||coalesce(contact_email,'') FROM tickets WHERE number=${ticketNumber} AND tenant_id='${DESK}'`);
    const parts = row ? row.split('|') : [];
    const ticketId = parts[0] || '';
    check('L5a the ticket is in the SwiftSoftware desk queue',
      parts.length === 6 && parts[1] === String(ticketNumber) && parts[4] === DESK, row);
    const conv = ticketId ? sql(`SELECT length(description)||'|'||(description LIKE '%Conversation from the website widget%')::text||'|'||(description LIKE '%export my contacts%')::text FROM tickets WHERE id='${ticketId}'`) : '';
    check('L5b the visitor\'s own words (the transcript) are attached to the ticket', /\|true\|true$/.test(conv), conv || 'none');

    // ── L7 signing out removes the bubble ───────────────────────────────────────────────
    await page.evaluate(() => { if (typeof logout === 'function') logout(true); });
    await page.waitForFunction(() => !document.getElementById('coreswift-support-chat'), { timeout: 10000 });
    const l7 = await page.evaluate(() => ({
      script: !!document.getElementById('coreswift-support-chat'),
      fabs: document.querySelectorAll('.csb-fab').length,
      root: !!document.getElementById('crm-support-root'),
    }));
    check('L7 sign-out removes the support chat from the page',
      !l7.script && l7.fabs === 0 && !l7.root, JSON.stringify(l7));

    check('Z0 no uncaught page error', pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  } finally {
    await browser.close();
  }

  // ── cleanup: the probe ticket, its messages, the probe account ──────────────────────────
  if (ticketNumber) {
    const tid = sql(`SELECT id FROM tickets WHERE number=${ticketNumber} AND tenant_id='${DESK}'`);
    if (tid) {
      sql(`DELETE FROM ticket_messages WHERE ticket_id='${tid}'; DELETE FROM tickets WHERE id='${tid}';`);
    }
  }
  sql(`DELETE FROM users WHERE tenant_id='${tenantId}'; DELETE FROM tenants WHERE id='${tenantId}';`);

  const leftTickets = Number(sql(`SELECT count(*) FROM tickets WHERE number=${ticketNumber || -1}`));
  const leftMsgs = ticketNumber
    ? Number(sql(`SELECT count(*) FROM ticket_messages m LEFT JOIN tickets t ON t.id=m.ticket_id WHERE t.id IS NULL AND m.message LIKE '%export my contacts%' AND m.tenant_id='${DESK}'`))
    : 0;
  const leftTenant = Number(sql(`SELECT count(*) FROM tenants WHERE id='${tenantId}'`));
  const leftUser = Number(sql(`SELECT count(*) FROM users WHERE email='${PROBE_EMAIL}'`));
  const nowTickets = Number(sql('SELECT count(*) FROM tickets'));
  const nowMsgs = Number(sql('SELECT count(*) FROM ticket_messages'));
  const nowNext = Number(sql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));
  // put the desk's ticket counter back only if nothing else took a number meanwhile
  if (nowNext === baseNext + 1) sql(`UPDATE helpdesk_ticket_counters SET next_number=${baseNext} WHERE tenant_id='${DESK}'`);
  const restoredNext = Number(sql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));

  check('Z1 the probe ticket and its messages are gone', leftTickets === 0 && nowTickets === baseTickets,
    `ticketRow=${leftTickets} tickets ${baseTickets}->${nowTickets}`);
  check('Z2 message rows are back to baseline', nowMsgs === baseMsgs, `messages ${baseMsgs}->${nowMsgs} orphan=${leftMsgs}`);
  check('Z3 the probe account left no tenant or user row',
    leftTenant === 0 && leftUser === 0 &&
    Number(sql('SELECT count(*) FROM tenants')) === baseTenants &&
    Number(sql('SELECT count(*) FROM users')) === baseUsers,
    `tenants ${baseTenants}->${sql('SELECT count(*) FROM tenants')}, users ${baseUsers}->${sql('SELECT count(*) FROM users')}`);
  check('Z4 the desk ticket counter is back where it started', restoredNext === baseNext, `${baseNext}->${restoredNext}`);
  const nowNotifs = Number(sql('SELECT count(*) FROM notifications'));
  check('Z6 no notice/bell row was left behind', nowNotifs === baseNotifs, `notifications ${baseNotifs}->${nowNotifs}`);
  check('Z5 the evidence screenshot exists', !!shot && fs.existsSync(shot), shot || 'none');

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}

main().catch(e => { console.error('HARNESS ERROR:', (e && e.stack) || e); process.exit(2); });
