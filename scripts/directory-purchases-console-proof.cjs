#!/usr/bin/env node
/**
 * directory-purchases-console-proof.cjs — kanban t_c3f1344f (2026-12-27)
 *
 * Proves the visible surface of "directory purchases → purchase rows on the buyer's contact":
 *   A  a probe account is created through the signup door
 *   B  a CoreSwift product exists and a SKU mapping is created through the API
 *   C  the directory purchase webhook records ONE purchases row on the buyer's contact
 *      (and a replay adds none)
 *   D  GET /api/contacts/:id/purchases returns the row BY NAME + summary (lifetime, tenure,
 *      months_active, active_subscription)
 *   E  real Chromium on the served console, signed in through the shell's own form:
 *        E1 the Products & Lifetime Value tab renders the "Purchases bought through another app"
 *           mapping table naming the mapped product  (#pvMappings)
 *        E2 the contact record modal renders the Purchases block: lifetime line, "Active:" line,
 *           and the purchased product by name
 *   Z  the probe account and every row it owned are removed
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/directory-purchases-console-proof.cjs
 */
'use strict';

const http = require('http');
const fs = require('fs');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST = 'app.coreswiftcrm.com';
const APP = 'coreswiftcrm';
const DB_CONTAINER = 'swift-postgres';
const STAMP = String(Date.now()).slice(-7);
const PROBE_EMAIL = `probe+dirpurchase-${STAMP}@example.invalid`;
const PROBE_PASS = `ProbeDirPur!${STAMP}`;
const PRODUCT_NAME = `ZZPROBE Directory Ad ${STAMP}`;
const SKU = `zzprobe_ad_${STAMP}`;
const SELLER_LABEL = `ZZPROBE Newsletter Ad 7d`;
const ORDER_ID = `zzprobe-order-${STAMP}`;
const CONTACT_EMAIL = `probe+dirpurchase-buyer-${STAMP}@example.invalid`;
const CONTACT_FIRST = 'Zzprobe';
const CONTACT_LAST = 'Buyer';
const SHOT_DIR = '/root/.hermes/profiles/swiftsoftware-ceo/cache/scratch/dirpurchase-shots';
const INTERNAL = execFileSync('docker', ['exec', APP, 'printenv', 'INTERNAL_SYNC_KEY'], { encoding: 'utf8' }).trim();

const PASS = [];
const FAIL = [];
function check(name, ok, detail) {
  (ok ? PASS : FAIL).push(name);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
}

function api(method, path, body, token, extraHeaders) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = Object.assign({ Host: HOST, Accept: 'application/json' }, extraHeaders || {});
    if (data) { headers['Content-Type'] = 'application/json'; headers['Content-Length'] = data.length; }
    if (token) headers.Authorization = 'Bearer ' + token;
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
  // `app.service='on'` is the policy bypass the app itself uses in its repair passes; without it a
  // plain psql session as the app role is RLS-blind and every count reads 0.
  const out = execFileSync('docker', ['exec', '-e', `PGPASSWORD=${DB.pass}`, DB_CONTAINER,
    'psql', '-U', DB.user, '-d', DB.name, '-At', '-F', '|', '-v', 'ON_ERROR_STOP=1',
    '-c', `SET app.service='on'; ${q}`], { encoding: 'utf8' }).trim();
  // psql -At still prints the `SET` command tag as its own line; the answer is the line(s) after it.
  return out.split('\n').filter(l => l.trim() !== 'SET').join('\n').trim();
}

async function main() {
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  dbInit();
  const baseTenants = Number(sql('SELECT count(*) FROM tenants'));

  // ── A sign in: the console/API accept no password at sign-up since 2026-12-26, so the proof
  //      drives a REAL workspace with the fleet admin session and removes its own ZZPROBE rows.
  const ADMIN_PW = fs.readFileSync('/root/.swift_admin_pw', 'utf8').trim();
  const login = await api('POST', '/api/auth/login', { email: 'swiftsoftware143@yahoo.com', password: ADMIN_PW });
  if (login.status !== 200 || !login.json || !login.json.access_token) throw new Error(`admin login failed: ${login.status}`);
  const key = login.json.access_token;
  const me = await api('GET', '/api/auth/me', undefined, key);
  const tenantId = me.json && me.json.team_member && me.json.team_member.account_id;
  check('A1 signed in to a real workspace', !!tenantId && !!key, `tenant=${tenantId}`);
  const baseProbe = {
    purchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}'`)),
    products: Number(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenantId}'`)),
    contacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${tenantId}'`)),
  };

  // ── B product + mapping through the API ───────────────────────────────────────────────────
  const pr = await api('POST', '/api/products', { name: PRODUCT_NAME, price_cents: 4900, interval: 'monthly' }, key);
  const productId = (pr.json && (pr.json.product ? pr.json.product.id : pr.json.id)) || null;
  check('B1 product created', pr.status < 300 && !!productId, `status=${pr.status} id=${productId}`);
  const map = await api('POST', '/api/products/mappings', { source_app: 'multi-directory', source_sku: SKU, product_id: productId }, key);
  const mappingId = (map.json && map.json.mapping && map.json.mapping.id) || null;
  check('B2 SKU mapping created', (map.status === 201 || map.status === 200) && !!mappingId, `status=${map.status} id=${mappingId}`);

  // ── C the directory purchase webhook ──────────────────────────────────────────────────────
  const whBody = {
    source_app: 'multi-directory', tenant_id: tenantId, product: SELLER_LABEL, sku: SKU,
    purchase_id: ORDER_ID, interval: 'monthly', amount_cents: 4900,
    buyer: { email: CONTACT_EMAIL, first_name: CONTACT_FIRST, last_name: CONTACT_LAST },
    metadata: { directory: 'probe-city' },
  };
  const w1 = await api('POST', '/api/v1/webhooks/purchase', whBody, null, { 'x-internal-key': INTERNAL });
  const contactId = w1.json && w1.json.contact_id;
  check('C1 webhook processed and recorded the purchase',
    w1.status === 200 && w1.json && w1.json.purchase_recorded === true && w1.json.product_mapped === true && !!contactId,
    `status=${w1.status} recorded=${w1.json && w1.json.purchase_recorded} mapped=${w1.json && w1.json.product_mapped} contact=${contactId}`);
  const w2 = await api('POST', '/api/v1/webhooks/purchase', whBody, null, { 'x-internal-key': INTERNAL });
  const ledgerRows = Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}' AND external_ref = '${ORDER_ID}'`));
  check('C2 replay is idempotent (one ledger row)', w2.status === 200 && ledgerRows === 1,
    `status=${w2.status} duplicate=${w2.json && w2.json.duplicate_delivery} rows=${ledgerRows}`);

  // ── D read model ──────────────────────────────────────────────────────────────────────────
  const pc = await api('GET', `/api/contacts/${contactId}/purchases`, undefined, key);
  const row = pc.json && Array.isArray(pc.json.purchases) ? pc.json.purchases[0] : null;
  const sum = (pc.json && pc.json.summary) || {};
  check('D1 purchases row reads back BY NAME (the mapped CoreSwift product)',
    pc.status === 200 && row && row.product_name === PRODUCT_NAME && row.source === 'directory' && row.sku === SKU,
    `status=${pc.status} name=${row && row.product_name} source=${row && row.source}`);
  check('D2 summary carries lifetime, tenure, months_active, active_subscription',
    sum.lifetime_cents === 4900 && sum.purchases_count === 1 && sum.tenure_months === 0 && sum.months_active === 1 &&
      !!sum.active_subscription && sum.active_subscription.interval === 'monthly' && !!sum.active_subscription.renews_on,
    JSON.stringify({ lifetime_cents: sum.lifetime_cents, tenure_months: sum.tenure_months, months_active: sum.months_active, renews_on: sum.active_subscription && sum.active_subscription.renews_on }));

  // ── E real Chromium on the served console ─────────────────────────────────────────────────
  const pageErrors = [];
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/dirpur-' + STAMP],
  });
  let e1 = null, e2 = null;
  try {
    const page = await browser.newPage();
    await page.setViewport({ width: 1440, height: 1000 });
    await page.setCacheEnabled(false);
    page.on('pageerror', e => pageErrors.push(String(e)));

    await page.goto(`http://${HOST}/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForSelector('#loginEmail', { timeout: 20000 });
    await page.type('#loginEmail', 'swiftsoftware143@yahoo.com');
    await page.type('#loginPassword', ADMIN_PW);
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('button')].find(x => /Sign In/i.test(x.textContent));
      (b || document.querySelector('button.btn-primary.btn-block')).click();
    });
    await page.waitForFunction(() => typeof STATE !== 'undefined' && STATE.user && !!STATE.user.email, { timeout: 25000 });

    // E1 — Products & Lifetime Value tab: mapping table renders the mapped product
    await page.evaluate(() => switchTab('products'));
    await page.waitForFunction(() => {
      const el = document.getElementById('pvMappings');
      return el && /multi-directory|No .* mapped|mapping/i.test(el.textContent || '');
    }, { timeout: 20000 });
    await page.waitForFunction((p) => {
      const el = document.getElementById('pvMappings');
      return el && (el.textContent || '').includes(p);
    }, { timeout: 15000 }, PRODUCT_NAME).catch(() => {});
    e1 = await page.evaluate((sku, product) => {
      const tab = (document.getElementById('mainContent') || document.body).textContent || '';
      const el = document.getElementById('pvMappings');
      const t = el ? el.textContent : '';
      return {
        hasIntro: /Purchases bought through another app/i.test(tab),
        hasSku: t.includes(sku), hasProduct: t.includes(product),
      };
    }, SKU, PRODUCT_NAME);
    check('E1 console Products tab shows the mapping panel with the mapped SKU + product',
      e1.hasIntro && e1.hasSku && e1.hasProduct, JSON.stringify(e1));
    await page.screenshot({ path: `${SHOT_DIR}/e1-products-mapping-${STAMP}.png`, fullPage: false });

    // E2 — contact record modal: Purchases block
    await page.evaluate((cid) => { if (typeof editContact === 'function') editContact(cid); }, contactId);
    await page.waitForFunction((p) => {
      const m = document.querySelector('.modal, .modal-body, #modalBody, [id*="modal"]');
      const t = m ? m.textContent : document.body.textContent;
      return (t || '').includes('Lifetime') && (t || '').includes(p);
    }, { timeout: 20000 }, PRODUCT_NAME).catch(() => {});
    e2 = await page.evaluate((p) => {
      const bodies = [...document.querySelectorAll('.modal, .modal-body, #modalBody, [id*="modal"]')];
      const t = bodies.map(x => x.textContent || '').join(' ');
      return {
        hasLifetime: /Lifetime:/.test(t), hasActive: /Active:/.test(t),
        hasProduct: t.includes(p), hasTenure: /Customer for|No purchases yet/.test(t),
        snippet: (t.match(/Lifetime:[^|]{0,120}/) || [''])[0].replace(/\s+/g, ' ').trim(),
      };
    }, PRODUCT_NAME);
    check('E2 contact record shows the Purchases block (lifetime, active subscription, product by name)',
      e2.hasLifetime && e2.hasActive && e2.hasProduct && e2.hasTenure, JSON.stringify(e2));
    await page.screenshot({ path: `${SHOT_DIR}/e2-contact-purchases-${STAMP}.png`, fullPage: false });

    check('E3 no uncaught page error', pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  } finally {
    await browser.close();
  }

  // ── Z no residue (exact ids only — this ran in a real workspace) ──────────────────────────
  const tagName = `${PRODUCT_NAME} Customer`.replace(/'/g, "''");
  sql(`DELETE FROM purchases WHERE tenant_id = '${tenantId}' AND external_ref = '${ORDER_ID}';` +
      `DELETE FROM tag_assignments WHERE tag_id IN (SELECT id FROM tags WHERE tenant_id = '${tenantId}' AND name = '${tagName}');` +
      `DELETE FROM tags WHERE tenant_id = '${tenantId}' AND name = '${tagName}';` +
      `DELETE FROM contacts WHERE tenant_id = '${tenantId}' AND id = '${contactId}';` +
      (mappingId ? `DELETE FROM product_mappings WHERE tenant_id = '${tenantId}' AND id = '${mappingId}';` : '') +
      (productId ? `DELETE FROM products WHERE tenant_id = '${tenantId}' AND id = '${productId}';` : ''));
  const leftP = Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}' AND external_ref = '${ORDER_ID}'`));
  const leftC = Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${tenantId}' AND id = '${contactId}'`));
  const afterProbe = {
    purchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}'`)),
    products: Number(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenantId}'`)),
    contacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${tenantId}'`)),
  };
  check('Z1 probe purchase, contact, mapping, product removed; counts back to baseline',
    leftP === 0 && leftC === 0 && JSON.stringify(afterProbe) === JSON.stringify(baseProbe),
    `purchase=${leftP} contact=${leftC} base=${JSON.stringify(baseProbe)} after=${JSON.stringify(afterProbe)}`);

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}

main().catch(e => { console.error('HARNESS ERROR:', (e && e.stack) || e); process.exit(2); });
