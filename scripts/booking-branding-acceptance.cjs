#!/usr/bin/env node
/**
 * booking-branding-acceptance.cjs — kanban t_76e3d6e4 (David, 2026-12-05).
 *
 * Proves the booking STYLE SYSTEM the way a tenant and an integration use it:
 *   A  API: set ONE colour + scheme + gradient + texture -> 200 with the applied palette; the public
 *      endpoint answers the same palette; an unreadable fill is refused 4xx IN WORDS; a text/ground
 *      pair too close to read is refused 4xx IN WORDS and nothing is written.
 *   M  MCP: tools/list offers the pair; a real set call returns the same applied values as the API;
 *      get reads the same palette the public page paints; an unreadable colour is refused.
 *   B  BROWSER: the served console requests the branding module, the controls are VISIBLE, a colour
 *      set through the Console's own Save repaints the public page (computed style), clearing falls
 *      back cleanly, a per-calendar override renders beside the workspace default, the calendar's
 *      Look and feel panel saves, a logo upload renders publicly, and an unreadable colour is
 *      refused on screen with the database unchanged.
 *   Z  every change restored (workspace red, no calendar override, no logo, key removed).
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/booking-branding-acceptance.cjs
 */
'use strict';
const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST = 'app.coreswiftcrm.com';
const PUB = 'booking.swiftsoftware.net';
const APP = 'coreswiftcrm';
const DB_CONTAINER = 'swift-postgres';
const PASS = [];
const FAIL = [];
const check = (n, ok, d) => { (ok ? PASS : FAIL).push(n); console.log(`${ok ? 'PASS' : 'FAIL'}  ${n}${d ? `  [${d}]` : ''}`); };
const sleep = ms => new Promise(r => setTimeout(r, ms));

let DB, TENANT, USER, SECRET;
function dbInit() {
  const url = execFileSync('docker', ['exec', APP, 'printenv', 'DATABASE_URL'], { encoding: 'utf8' }).trim();
  const m = /^postgres:\/\/([^:]+):([^@]*)@[^/]+\/(\w+)/.exec(url);
  DB = { user: m[1], pass: m[2], name: m[3] };
  SECRET = execFileSync('docker', ['exec', APP, 'printenv', 'JWT_SECRET'], { encoding: 'utf8' }).trim();
}
function sql(q) {
  return execFileSync('docker', ['exec', '-e', `PGPASSWORD=${DB.pass}`, DB_CONTAINER,
    'psql', '-U', DB.user, '-d', DB.name, '-At', '-q', '-v', 'ON_ERROR_STOP=1', '-c', q], { encoding: 'utf8' }).trim();
}
function b64(b) { return Buffer.from(b).toString('base64url'); }
function jwt(sub, aid) {
  const now = Math.floor(Date.now() / 1000);
  const head = b64(JSON.stringify({ alg: 'HS256', typ: 'JWT' }));
  const body = b64(JSON.stringify({ sub, aid, role: 'owner', iat: now, exp: now + 3600, iss: 'coreswift', aud: 'coreswift-api' }));
  const sig = crypto.createHmac('sha256', SECRET).update(`${head}.${body}`).digest('base64url');
  return `${head}.${body}.${sig}`;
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
  const out = await httpReq(HOST, 'POST', '/api/mcp', { jsonrpc: '2.0', id: 1, method, params }, token,
    { Accept: 'application/json, text/event-stream' });
  return out.json || {};
}
function mcpText(res) {
  const t = (((res.result || {}).content) || [{}])[0].text || '';
  try { return JSON.parse(t); } catch (e) { return { raw: t }; }
}
/* AppError answers {"error":true,"message":"…"} — the sentence is in `message`, and `error` is a
 * boolean flag. Read the words, never the flag (a flag stringifies to "true"). */
function words(j) {
  if (j && typeof j === 'object') return String(j.message || j.error || j.raw || '');
  return String(j == null ? '' : j);
}
/* tools/list is PAGINATED (nextCursor). A real client follows the cursor; read every page. */
async function mcpAllTools(token) {
  const names = [];
  let cursor = null, pages = 0;
  do {
    const r = await mcp(token, 'tools/list', cursor ? { cursor } : {});
    const res = r.result || {};
    (res.tools || []).forEach(t => names.push(t.name));
    cursor = res.nextCursor || null;
    pages++;
  } while (cursor && pages < 40);
  return { names, pages };
}

async function main() {
  dbInit();
  TENANT = sql("SELECT id FROM tenants WHERE slug='swiftsoftware'");
  USER = sql(`SELECT id FROM users WHERE tenant_id='${TENANT}' AND (is_active IS NULL OR is_active) ORDER BY (role='account_owner') DESC, created_at LIMIT 1`);
  const token = jwt(USER, TENANT);
  const original = JSON.parse(execFileSync('curl', ['-s', `http://127.0.0.1:80/api/account/branding`, '-H', `Host: ${HOST}`, '-H', `Authorization: Bearer ${token}`], { encoding: 'utf8' }));
  const ORIG = {
    name: original.brand_name, support: original.support_name, support2: original.support_name,
    from: original.email_from, primary: original.primary_color || '#de0a07',
    scheme: original.scheme || 'monochromatic', gradient: !!original.gradient, pattern: original.pattern || 'none',
  };

  // ── A. API ─────────────────────────────────────────────────────────────────────────────────
  const setApi = (body) => httpReq(HOST, 'PUT', '/api/account/branding', body, token);
  let st = await setApi({ primary_color: '#157d97', brand_color: '#157d97', scheme: 'analogous', gradient: true, pattern: 'dots' });
  check('A1 PUT /api/account/branding sets ONE colour + scheme + gradient + texture', st.status === 200 && st.json.style && st.json.style.primary === '#157d97',
    `HTTP ${st.status} primary=${st.json && st.json.style && st.json.style.primary}`);
  const accent = st.json.style.accent;
  check('A1b the scheme generates a DIFFERENT highlight (analogous)', accent && accent.toLowerCase() !== '#157d97', `accent=${accent}`);
  let pub = (await httpReq(PUB, 'GET', '/api/public/booking/c/discovery-call')).json;
  check('A2 the PUBLIC endpoint answers the same applied palette', pub.branding.style.primary === '#157d97' && pub.branding.style.pattern === 'dots' && !!pub.branding.style.gradient,
    `primary=${pub.branding.style.primary} pattern=${pub.branding.style.pattern}`);

  st = await setApi({ primary_color: '#787878' });
  const msg = words(st.json);
  check('A3 an unreadable fill is REFUSED 4xx with the reason in words', st.status >= 400 && st.status < 500 && /readable|contrast/i.test(msg),
    `HTTP ${st.status} "${msg.slice(0, 90)}"`);
  const unchanged = sql(`SELECT primary_color FROM tenants WHERE id='${TENANT}'`);
  check('A3b …and nothing was written', unchanged === '#157d97', `db=${unchanged}`);

  const calId = sql(`SELECT id FROM booking_calendars WHERE tenant_id='${TENANT}' AND slug='demo'`);
  st = await httpReq(HOST, 'PATCH', `/api/booking/calendars/${calId}`, { settings: { theme: { brand: '#157d97', ink: '#111827', bg: '#0f172a' } } }, token);
  const cmsg = words(st.json);
  check('A4 a text/ground pair too close to read is REFUSED 4xx in words', st.status >= 400 && st.status < 500 && /too close|contrast|read/i.test(cmsg),
    `HTTP ${st.status} "${String(cmsg).slice(0, 90)}"`);

  // ── M. MCP ─────────────────────────────────────────────────────────────────────────────────
  const key = 'csk_' + crypto.randomBytes(32).toString('hex');
  const digest = crypto.createHash('sha256').update(key).digest('hex');
  const keyId = sql(`INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) VALUES ('${TENANT}','${USER}','probe-branding-${Date.now()}','${digest}','${key.slice(0, 12)}',true,'workspace') RETURNING id`);
  const all = await mcpAllTools(key);
  const names = all.names;
  check('M1 MCP tools/list offers the branding pair', names.includes('coreswift_booking_get_calendar_branding') && names.includes('coreswift_booking_set_calendar_branding'),
    `${names.length} tool(s) over ${all.pages} page(s)`);
  let call = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_branding', arguments: { calendar_id: calId, colour: '#0a7d32', scheme: 'monochromatic' } }));
  check('M2 MCP set returns the SAME applied values the API computes', !!call.branding && call.branding.primary === '#0a7d32',
    `primary=${call.branding && call.branding.primary}`);
  call = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_get_calendar_branding', arguments: { calendar_id: calId } }));
  const demoPub = (await httpReq(PUB, 'GET', '/api/public/booking/c/demo')).json;
  check('M3 MCP get matches what the public page paints for that calendar', call.branding.primary === demoPub.branding.style.primary && call.branding.primary === '#0a7d32',
    `mcp=${call.branding.primary} public=${demoPub.branding.style.primary}`);
  call = mcpText(await mcp(key, 'tools/call', { name: 'coreswift_booking_set_calendar_branding', arguments: { calendar_id: calId, colour: '#787878' } }));
  check('M4 MCP refuses an unreadable colour in words', /readable|contrast/i.test(JSON.stringify(call)), JSON.stringify(call).slice(0, 120));

  // ── B. BROWSER ─────────────────────────────────────────────────────────────────────────────
  const requests = [];
  const browser = await puppeteer.launch({ headless: 'new', executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', `--host-resolver-rules=MAP ${HOST} 127.0.0.1, MAP ${PUB} 127.0.0.1`, '--disable-features=HttpsUpgrades,HttpsFirstMode', '--user-data-dir=/tmp/brandacc-' + Date.now()] });
  const page = await browser.newPage();
  page.on('request', r => requests.push(r.url()));
  const errs = []; page.on('pageerror', e => errs.push(String(e)));

  await page.goto(`https://${HOST}/login`, { waitUntil: 'domcontentloaded' });
  await page.evaluate((t, u, email) => {
    localStorage.setItem('crm_token', t);
    localStorage.setItem('crm_user', JSON.stringify({ id: u, email, role: 'account_owner', tenant_id: null }));
  }, token, USER, sql(`SELECT email FROM users WHERE id='${USER}'`));
  await page.goto(`https://${HOST}/#branding`, { waitUntil: 'networkidle2' });
  await sleep(2500);
  if (!(await page.$('#brandColorHex'))) {
    const diag = await page.evaluate(() => ({ href: location.href, login: (document.getElementById('loginScreen') || {}).style && getComputedStyle(document.getElementById('loginScreen')).display, text: (document.body.innerText || '').replace(/\s+/g, ' ').slice(0, 160) }));
    console.log('DIAG', JSON.stringify(diag));
    await page.evaluate(() => { if (typeof showApp === 'function') { try { showApp(); } catch (e) {} } if (typeof switchTab === 'function') { try { switchTab('branding'); } catch (e) {} } });
    await sleep(1500);
  }
  if (!(await page.$('#brandColorHex'))) {
    const st = await page.evaluate(() => ({ tok: !!localStorage.getItem('crm_token'), href: location.href }));
    console.log('DIAG2', JSON.stringify(st));
  }
  await page.waitForSelector('#brandColorHex', { timeout: 15000 });
  const visible = await page.evaluate(() => ['brandColor', 'brandColorHex', 'brandScheme', 'brandPattern', 'brandGradient']
    .every(id => { const el = document.getElementById(id); if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }));
  check('B1 the served console LOADS the branding module', requests.some(u => /\/modules\/branding(\.min)?\.js/.test(u)), (requests.find(u => /branding/.test(u)) || 'none'));
  check('B2 the colour / scheme / texture / gradient controls are VISIBLE in the running shell', visible);
  const swatches = await page.$eval('#brandStyleSwatches', el => el.textContent || '').catch(() => '');
  check('B2b the screen draws the generated palette', /Generated palette/i.test(swatches), swatches.slice(0, 60));
  // THE GUIDE ENTRY LIVES ON THE SCREEN WHERE THEY CHANGE IT (David's rule: UI + API + MCP + guide).
  const guide = await page.evaluate(() => {
    const t = document.getElementById('ig-toggle');
    if (!t) return { present: false };
    const panel = document.getElementById('ig-panel');
    if (panel && !panel.classList.contains('open')) t.click();
    return {
      present: true,
      title: (document.getElementById('ig-title') || {}).textContent || '',
      desc: (document.getElementById('ig-desc') || {}).textContent || '',
      open: !!(panel && panel.classList.contains('open')),
    };
  });
  check('B2c the branding screen carries its own guide entry (scheme models + contrast rule)',
    guide.present && guide.open && /branding/i.test(guide.title) && /monochromatic/i.test(guide.desc) && /analogous/i.test(guide.desc) && /contrast/i.test(guide.desc),
    `${guide.title}: ${String(guide.desc).slice(0, 70)}`);

  // set through the console's own Save
  await page.evaluate(() => {
    document.getElementById('brandColorHex').value = '#157d97';
    document.getElementById('brandColorHex').dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('brandScheme').value = 'analogous';
    document.getElementById('brandPattern').value = 'dots';
    document.getElementById('brandGradient').checked = true;
    document.querySelector('[data-ops="branding-save"]').click();
  });
  await page.waitForFunction(() => /Branding saved/.test((document.getElementById('brandingStatus') || {}).textContent || ''), { timeout: 20000 });
  const pub1 = await browser.newPage();
  await pub1.goto(`https://${PUB}/book/discovery-call`, { waitUntil: 'networkidle2' });
  await pub1.waitForSelector('.cta', { timeout: 20000 });
  await sleep(600);
  const paint1 = await pub1.evaluate(() => {
    const cta = document.querySelector('.cta');
    const cs = getComputedStyle(cta);
    const root = getComputedStyle(document.documentElement);
    return { bg: cs.backgroundColor, label: cs.color, accent: root.getPropertyValue('--accent').trim(), image: getComputedStyle(document.body).backgroundImage, title: document.title, by: (document.querySelector('.brandby') || {}).textContent || '' };
  });
  check('B3 CONSOLE -> PUBLIC: the button paints the colour set in the console', paint1.bg === 'rgb(21, 125, 151)', paint1.bg);
  check('B3b the gradient and the texture reach the page', /linear-gradient/.test(paint1.image) && /radial-gradient/.test(paint1.image), paint1.image.slice(0, 80));
  check('B3c the generated highlight differs and the brand name is in the title/header', paint1.accent && paint1.accent.toLowerCase() !== '#157d97' && /SwiftSoftware/.test(paint1.title) && /SwiftSoftware/.test(paint1.by),
    `accent=${paint1.accent} title=${paint1.title}`);

  // clear it -> default palette
  await page.bringToFront();
  await page.evaluate(() => { const h = document.getElementById('brandColorHex'); h.value = ''; h.dispatchEvent(new Event('input', { bubbles: true })); document.querySelector('[data-ops="branding-save"]').click(); });
  await page.waitForFunction(() => /Branding saved/.test((document.getElementById('brandingStatus') || {}).textContent || ''), { timeout: 20000 });
  await pub1.reload({ waitUntil: 'networkidle2' }); await sleep(500);
  const paint0 = await pub1.evaluate(() => getComputedStyle(document.querySelector('.cta')).backgroundColor);
  check('B4 CLEARED -> clean fallback to the default palette', paint0 === 'rgb(90, 93, 240)', paint0);

  // restore the workspace colour (red) through the console
  await page.bringToFront();
  await page.evaluate(() => {
    const h = document.getElementById('brandColorHex'); h.value = '#de0a07'; h.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('brandScheme').value = 'monochromatic';
    document.getElementById('brandPattern').value = 'none';
    document.getElementById('brandGradient').checked = false;
    document.querySelector('[data-ops="branding-save"]').click();
  });
  await page.waitForFunction(() => /Branding saved/.test((document.getElementById('brandingStatus') || {}).textContent || ''), { timeout: 20000 });
  await pub1.reload({ waitUntil: 'networkidle2' }); await sleep(500);
  check('B5 workspace restored: the public page paints SwiftSoftware red', await pub1.evaluate(() => getComputedStyle(document.querySelector('.cta')).backgroundColor) === 'rgb(222, 10, 7)');

  // per-calendar override beside the workspace default, through the calendar's own panel —
  // walked the way a tenant does it: Booking tab -> click the calendar row -> Look and feel.
  await page.bringToFront();
  await page.evaluate(() => switchTab('booking'));
  await page.waitForSelector(`tr[onclick*="bkOpen('${calId}')"]`, { timeout: 30000 });
  await page.evaluate(id => document.querySelector(`tr[onclick*="bkOpen('${id}')"]`).click(), calId);
  await page.waitForSelector('#bkThBrandHex', { visible: true, timeout: 30000 });
  const calVisible = await page.evaluate(() => ['bkThInherit', 'bkThBrand', 'bkThBrandHex', 'bkThScheme', 'bkThPattern', 'bkThGradient'].every(id => { const el = document.getElementById(id); return el && el.getBoundingClientRect().width > 0; }));
  check('B6 the CALENDAR Look and feel panel exposes colour/scheme/texture/gradient', calVisible);
  await page.evaluate(() => {
    const inherit = document.getElementById('bkThInherit'); if (inherit.checked) { inherit.checked = false; bkThemeInheritToggle(); }
    const h = document.getElementById('bkThBrandHex'); h.value = '#0a7d32'; h.dispatchEvent(new Event('input', { bubbles: true }));
    document.getElementById('bkThScheme').value = 'monochromatic';
  });
  await page.evaluate(() => { const b = [...document.querySelectorAll('button')].find(x => /Save look/.test(x.textContent)); b && b.click(); });
  await sleep(1500);
  const demoPage = await browser.newPage();
  await demoPage.goto(`https://${PUB}/book/demo`, { waitUntil: 'networkidle2' });
  await demoPage.waitForSelector('.cta', { timeout: 20000 }); await sleep(500);
  const demoBg = await demoPage.evaluate(() => getComputedStyle(document.querySelector('.cta')).backgroundColor);
  await pub1.reload({ waitUntil: 'networkidle2' }); await sleep(400);
  const wsBg = await pub1.evaluate(() => getComputedStyle(document.querySelector('.cta')).backgroundColor);
  check('B7 TWO calendars, two brands: demo override vs workspace default', demoBg === 'rgb(10, 125, 50)' && wsBg === 'rgb(222, 10, 7)', `demo=${demoBg} workspace=${wsBg}`);

  // ANOTHER TENANT keeps ITS OWN colours on its own address — the same renderer, the same rules,
  // no host-side override. Xride Drivers' workspace colour is #3b82f6.
  const other = await browser.newPage();
  await other.goto('https://xride-drivers.coreswiftcrm.com/b/consultations', { waitUntil: 'networkidle2' });
  await other.waitForSelector('.cta', { timeout: 25000 });
  await sleep(600);
  const o = await other.evaluate(() => ({
    bg: getComputedStyle(document.querySelector('.cta')).backgroundColor,
    title: document.title,
    by: (document.querySelector('.brandby') || {}).textContent || '',
  }));
  check('B7b ANOTHER tenant paints ITS own colour on its own public address',
    o.bg === 'rgb(59, 130, 246)' && /Xride/i.test(o.title + ' ' + o.by), `${o.bg} · ${o.title}`);
  await other.close();

  // logo upload renders publicly
  // A REAL 64x32 PNG (the previous inline blob had a corrupt deflate stream, so the server's own
  // image decoder refused it and the probe mis-read that refusal as "the page does not paint a logo").
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAEAAAAAgCAIAAAAt/+nTAAAAN0lEQVR42u3PQQkAAAgEsHsbx352N4NPYbACS02/FgEBAQEBAQEBAQEBAQEBAQEBAQEBAQGBqwVuUchMFop3tAAAAABJRU5ErkJggg==', 'base64');
  fs.writeFileSync('/tmp/brand-probe-logo.png', png);
  await page.bringToFront();
  await page.goto(`https://${HOST}/#branding`, { waitUntil: 'networkidle2' });
  await sleep(1500);
  if (!(await page.$('#brandLogoFile'))) {
    await page.evaluate(() => { if (typeof showApp === 'function') { try { showApp(); } catch (e) {} } if (typeof switchTab === 'function') { try { switchTab('branding'); } catch (e) {} } });
    await sleep(1200);
  }
  await page.waitForSelector('#brandLogoFile', { timeout: 25000 });
  const input = await page.$('#brandLogoFile');
  await input.uploadFile('/tmp/brand-probe-logo.png');
  await page.evaluate(() => window.uploadBrandingLogo());
  await sleep(3000);
  const upStatus = await page.$eval('#brandingStatus', el => (el.textContent || '')).catch(() => '');
  const storedLogo = sql(`SELECT coalesce(logo_url,'') FROM tenants WHERE id='${TENANT}'`);
  await pub1.reload({ waitUntil: 'networkidle2' }); await sleep(700);
  const logo = await pub1.evaluate(() => { const img = document.querySelector('img.brandlogo'); return img ? { ok: img.complete && img.naturalWidth > 0, src: img.src } : null; });
  check('B8 an uploaded logo renders on the PUBLIC page', !!logo && logo.ok, logo ? logo.src : `no img · status="${upStatus}" · stored="${storedLogo}"`);

  // unreadable colour refused ON SCREEN, nothing broken stored
  await page.bringToFront();
  await page.evaluate(() => { const h = document.getElementById('brandColorHex'); h.value = '#787878'; h.dispatchEvent(new Event('input', { bubbles: true })); document.querySelector('[data-ops="branding-save"]').click(); });
  await sleep(1500);
  const refusal = await page.$eval('#brandingStatus', el => el.textContent || '');
  check('B9 the console REFUSES an unreadable colour in words', /readable|contrast/i.test(refusal), refusal.slice(0, 110));
  check('B9b …and the stored colour did not change', sql(`SELECT primary_color FROM tenants WHERE id='${TENANT}'`) === '#de0a07');

  await browser.close();

  // ── Z. restore everything ──────────────────────────────────────────────────────────────────
  await httpReq(HOST, 'PUT', '/api/account/branding', {
    brand_name: ORIG.name, support_name: ORIG.support, email_from: ORIG.from,
    primary_color: ORIG.primary, brand_color: ORIG.primary, scheme: ORIG.scheme, gradient: ORIG.gradient, pattern: ORIG.pattern,
  }, token);
  await httpReq(HOST, 'PATCH', `/api/booking/calendars/${calId}`, { settings: { theme: { font: 'system', logo_url: '' } } }, token);
  await httpReq(HOST, 'DELETE', '/api/account/branding/logo', undefined, token);
  sql(`DELETE FROM personal_api_keys WHERE id='${keyId}'`);
  const finalPrimary = sql(`SELECT primary_color FROM tenants WHERE id='${TENANT}'`);
  const finalTheme = sql(`SELECT coalesce(settings->'theme'->>'brand','') FROM booking_calendars WHERE id='${calId}'`);
  check('Z restored: workspace red, calendar override cleared, key removed', finalPrimary === '#de0a07' && finalTheme === '',
    `primary=${finalPrimary} theme.brand='${finalTheme}'`);
  check('Z2 no uncaught page errors while driving the console', errs.length === 0, errs.slice(0, 2).join(' | '));

  console.log(`\n=== ${PASS.length} passed, ${FAIL.length} failed ===`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}
main().catch(e => { console.error('HARNESS ERROR', e && e.stack || e); process.exit(2); });
