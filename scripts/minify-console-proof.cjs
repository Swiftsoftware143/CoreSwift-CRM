#!/usr/bin/env node
/**
 * minify-console-proof.cjs — kanban t_6dc0ecf5 ("Minify the console modules")
 *
 * Both CoreSwift consoles are CLASSIC scripts (one shared global scope, no imports), so their
 * minified twins must keep every top-level name. This proves the shipped pages in real Chromium
 * against the live vhosts:
 *
 *   T1 the tenant console (app.coreswiftcrm.com) paints after sign-in through its own form
 *   T2 every module it loads is a *.min.js twin; no readable /modules/*.js is fetched
 *   T3 each twin's bytes == the served file's bytes (sha256), and the count matches the tree (42)
 *   T4 tabs render (their renderers were registered by the minified modules)
 *   A1..A4 the same four legs on the admin console (admin.coreswiftcrm.com, 53 modules)
 *   Z  no uncaught page error / console error on either console; probe workspace removed
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/minify-console-proof.cjs
 * Chromium: /usr/bin/chromium (override with CHROME_PATH).
 */
'use strict';

const http = require('http');
const crypto = require('crypto');
const fs = require('fs');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST_T = 'app.coreswiftcrm.com';
const HOST_A = 'admin.coreswiftcrm.com';
const APP = 'coreswiftcrm';
const DB_CONTAINER = 'swift-postgres';
const STAMP = String(Date.now()).slice(-7);
const PROBE_EMAIL = `probe-minify-${STAMP}@local.coreswift`;
const PROBE_PASS = `ProbeMinify!${STAMP}`;

const TREE = {
  tenant: { dir: '/opt/swift/nginx/www-app/coreswift/modules', expect: 43, host: HOST_T, tabs: ['dashboard', 'contacts', 'tasks', 'tickets', 'analytics', 'feedback'] },
  admin: { dir: '/opt/swift/nginx/www-admin/coreswift/modules', expect: 53, host: HOST_A, tabs: ['dashboard', 'tickets', 'features-plans', 'users', 'tenants', 'plan-requests', 'tasks', 'integrations', 'feedback'] },
};

const PASS = [];
const FAIL = [];
function check(name, ok, detail) {
  (ok ? PASS : FAIL).push(name);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
}

function api(method, path, body, host) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = { Host: host, Accept: 'application/json' };
    if (data) { headers['Content-Type'] = 'application/json'; headers['Content-Length'] = data.length; }
    const req = http.request({ host: '127.0.0.1', port: 80, path, method, headers }, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        const raw = Buffer.concat(chunks).toString('utf8');
        let json = null;
        try { json = raw ? JSON.parse(raw) : null; } catch (e) { json = { raw: raw.slice(0, 400) }; }
        resolve({ status: res.statusCode, json, raw });
      });
    });
    req.on('error', reject);
    if (data) req.write(data);
    req.end();
  });
}

let DB = null;
function dbInit() {
  const url = execFileSync('docker', ['exec', APP, 'printenv', 'DATABASE_URL'], { encoding: 'utf8' }).trim();
  const m = /^postgres:\/\/([^:]+):([^@]*)@[^/]+\/(\w+)/.exec(url);
  if (!m) throw new Error('cannot parse DATABASE_URL');
  DB = { user: m[1], pass: m[2], name: m[3] };
}
function sql(q) {
  return execFileSync('docker', ['exec', '-e', `PGPASSWORD=${DB.pass}`, DB_CONTAINER,
    'psql', '-U', DB.user, '-d', DB.name, '-At', '-F', '|', '-v', 'ON_ERROR_STOP=1', '-c', q],
    { encoding: 'utf8' }).trim();
}

const sha = b => crypto.createHash('sha256').update(b).digest('hex');
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function proveConsole(browser, key, email, pass) {
  const cfg = TREE[key];
  const page = await browser.newPage();
  await page.setViewport({ width: 1440, height: 1000 });
  await page.setCacheEnabled(false);
  const pageErrors = [];
  const consoleErrors = [];
  const modResponses = [];
  page.on('pageerror', e => pageErrors.push(String(e).slice(0, 200)));
  // A failed SUBRESOURCE (e.g. the Free-plan 402 on a screen this probe workspace cannot open) is a
  // network answer, not a JS error — puppeteer reports it as type 'error'. Counted separately.
  const netFailures = [];
  page.on('console', m => {
    if (m.type() !== 'error') return;
    const t = m.text();
    if (/^Failed to load resource/.test(t)) { netFailures.push(t.slice(0, 120)); return; }
    consoleErrors.push(t.slice(0, 200));
  });
  page.on('response', r => {
    const u = r.url();
    if (/\/modules\/[^/]+\.js(\?|$)/.test(u)) modResponses.push(r);
  });

  await page.goto(`http://${cfg.host}/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
  await page.waitForSelector('#loginEmail', { timeout: 20000 });
  await page.type('#loginEmail', email);
  await page.type('#loginPassword', pass);
  await page.evaluate(() => {
    const b = [...document.querySelectorAll('button')].find(x => /Sign In/i.test(x.textContent));
    (b || document.querySelector('button.btn-primary.btn-block')).click();
  });
  await page.waitForFunction(() => typeof STATE !== 'undefined' && STATE.user && !!STATE.user.email, { timeout: 25000 });
  await page.evaluate(() => { try { switchTab('dashboard'); } catch (e) {} });
  await sleep(2500);
  try { await page.waitForNetworkIdle({ idleTime: 700, timeout: 20000 }); } catch (e) { /* console keeps polling; module load is what matters */ }
  await sleep(1500);

  // leg 1 — it painted
  const painted = await page.evaluate(() => ({
    nav: document.querySelectorAll('#navItems .nav-item, #sidebar .nav-item, .nav-item').length,
    body: (document.body.innerText || '').trim().length,
    // STATE is a top-level `const` in a classic script: it lives in the global lexical scope, NOT on
    // window. Reading window.STATE silently yields undefined and would "fail" a working console.
    user: (typeof STATE !== 'undefined' && STATE.user && STATE.user.email) || '',
  }));
  check(`${key.toUpperCase()}1 console paints after sign-in (nav + content)`,
    painted.body > 500 && painted.nav >= 3 && painted.user === email,
    `nav=${painted.nav} text=${painted.body}B user=${painted.user}`);

  // leg 2 — every module fetched is a minified twin
  const urls = modResponses.map(r => r.url());
  const readable = urls.filter(u => !/\.min\.js(\?|$)/.test(u));
  const twins = urls.filter(u => /\.min\.js(\?|$)/.test(u));
  const statuses = modResponses.filter(r => r.status() !== 200).map(r => `${r.url()} -> ${r.status()}`);
  check(`${key.toUpperCase()}2 every module fetched is a .min.js twin, none readable`,
    readable.length === 0 && statuses.length === 0 && twins.length > 0,
    `twins=${twins.length} readable=${readable.slice(0, 2).join(',')} bad=${statuses.slice(0, 2).join(',')}`);

  // leg 3 — the bytes are the served twins' bytes, and the whole tree was loaded
  const unique = [];
  const seen = new Set();
  for (const r of modResponses) {
    const u = r.url().split('?')[0];
    if (seen.has(u)) continue;
    seen.add(u);
    try { unique.push({ u, body: await r.buffer(), status: r.status() }); } catch (e) { /* gone */ }
  }
  const mismatched = [];
  let bytes = 0;
  for (const { u, body } of unique) {
    const name = u.split('/').pop();
    const disk = `${cfg.dir}/${name}`;
    if (!fs.existsSync(disk)) { mismatched.push(`${name}:not-in-tree`); continue; }
    bytes += body.length;
    if (sha(body) !== sha(fs.readFileSync(disk))) mismatched.push(`${name}:bytes`);
  }
  check(`${key.toUpperCase()}3 each twin served == its file on disk, whole tree loaded (${cfg.expect} modules)`,
    mismatched.length === 0 && unique.length === cfg.expect,
    `loaded=${unique.length}/${cfg.expect} bytes=${bytes} mismatched=${mismatched.slice(0, 3).join(',')}`);

  // leg 4 — renderers registered by the minified modules actually run
  const rendered = [];
  const tabsBroken = [];
  for (const tab of cfg.tabs) {
    const before = pageErrors.length;
    const len = await page.evaluate((t) => {
      try { switchTab(t); } catch (e) { return -1; }
      return 0;
    }, tab);
    await sleep(1200);
    const text = await page.evaluate(() => (document.getElementById('content') || document.body).innerText.trim().length);
    rendered.push(`${tab}:${text}`);
    if (len === -1 || text < 40 || pageErrors.length > before) tabsBroken.push(tab);
  }
  check(`${key.toUpperCase()}4 ${cfg.tabs.length} tabs render through the minified renderers`,
    tabsBroken.length === 0, `broken=${tabsBroken.join(',') || 'none'} ${rendered.join(' ')}`);

  if (process.env.SHOT_DIR) {
    fs.mkdirSync(process.env.SHOT_DIR, { recursive: true });
    await page.screenshot({ path: `${process.env.SHOT_DIR}/minify-${key}.png`, fullPage: false });
  }

  check(`${key.toUpperCase()}5 no uncaught page error`, pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  check(`${key.toUpperCase()}6 no JavaScript console error (network-status failures listed, none on /modules/)`,
    consoleErrors.length === 0,
    `js_errors=${consoleErrors.slice(0, 2).join(' | ')} net_failures=${netFailures.length}${netFailures.length ? ' (' + [...new Set(netFailures)].slice(0, 2).join(' | ') + ')' : ''}`);

  await page.close();
  return { twins: twins.length, bytes };
}

async function main() {
  dbInit();
  const baseTenants = Number(sql('SELECT count(*) FROM tenants'));

  const reg = await api('POST', '/api/auth/register', {
    name: 'Minify Proof', email: PROBE_EMAIL, password: PROBE_PASS,
    account_name: `Minify Proof ${STAMP}`, account_slug: `minifyproof-${STAMP}`,
  }, HOST_T);
  if (reg.status !== 200 && reg.status !== 201) {
    throw new Error(`probe signup failed: ${reg.status} ${JSON.stringify(reg.json).slice(0, 300)}`);
  }
  const tenantId = reg.json.account.id;
  sql(`UPDATE users SET is_platform_admin = true WHERE email = '${PROBE_EMAIL}'`);

  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST_T} 127.0.0.1, MAP ${HOST_A} 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/minifyproof-' + STAMP],
  });
  let totals = {};
  try {
    totals.tenant = await proveConsole(browser, 'tenant', PROBE_EMAIL, PROBE_PASS);
    totals.admin = await proveConsole(browser, 'admin', PROBE_EMAIL, PROBE_PASS);
  } finally {
    await browser.close();
    sql(`DELETE FROM custom_objects WHERE tenant_id = '${tenantId}'; ` +
        `DELETE FROM users WHERE tenant_id = '${tenantId}'; ` +
        `DELETE FROM tenants WHERE id = '${tenantId}';`);
  }

  const left = Number(sql(`SELECT count(*) FROM tenants WHERE id = '${tenantId}'`));
  const now = Number(sql('SELECT count(*) FROM tenants'));
  check('Z1 probe workspace removed, tenant counter back to baseline',
    left === 0 && now === baseTenants, `tenants ${baseTenants}->${now}`);

  console.log(`\nserved bytes: tenant ${totals.tenant && totals.tenant.bytes}B, admin ${totals.admin && totals.admin.bytes}B`);
  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}

main().catch(e => { console.error('HARNESS ERROR:', (e && e.stack) || e); process.exit(2); });
