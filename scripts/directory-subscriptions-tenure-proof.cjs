#!/usr/bin/env node
/**
 * directory-subscriptions-tenure-proof.cjs — kanban t_64f09d1f (2026-12-27)
 *
 * Proves directory SUBSCRIPTIONS with tenure on a CoreSwift contact:
 *   A  sign in as the workspace owner; baseline counts of the probe tables
 *   B  two CoreSwift products + their SKU mappings created through the API
 *   C  a Premium monthly subscription: 6 billed cycles through the purchase webhook
 *      (subscription.created + 5x subscription.renewed), replay of a cycle is a no-op
 *   D  GET /api/contacts/:id/purchases reads back BY NAME:
 *        - six purchase rows, each with its subscription_id and its own period
 *        - subscription active, cycles 6, months 6, tenure "<Premium> · 6 months"
 *        - lifetime = 6 x amount, months_active = 6, active_subscription = the Premium plan
 *   E  a Featured monthly subscription: created, renewed (2 cycles), then cancelled
 *        - cancel flips the subscription AND its 2 paid rows to cancelled (churn readable)
 *        - tenure keeps its history: "<Featured> · 2 months, ended <date>"
 *        - the Premium plan is still the active subscription; cancelled_cents is reported
 *        - replaying the cancel is a no-op
 *   G  real Chromium on the served console: the contact record renders the subscriptions
 *      block with "<Premium> · 6 months" and the ended Featured tenure, the Covers column,
 *      and no uncaught page error
 *   F  upgrade as a replacing subscription: the older subscription closes (end_reason replaced)
 *      and its paid row flips to cancelled
 *   Z  every probe row removed; counts back to baseline
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/directory-subscriptions-tenure-proof.cjs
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
const ADMIN_PW = fs.readFileSync('/root/.swift_admin_pw', 'utf8').trim();
const INTERNAL = execFileSync('docker', ['exec', APP, 'printenv', 'INTERNAL_SYNC_KEY'], { encoding: 'utf8' }).trim();
const PREMIUM_NAME = `ZZPROBE Premium ${STAMP}`;
const FEATURED_NAME = `ZZPROBE Featured ${STAMP}`;
const PREMIUM_SKU = `zzprobe_premium_${STAMP}`;
const FEATURED_SKU = `zzprobe_featured_${STAMP}`;
const CONTACT_EMAIL = `probe+dirsubs-${STAMP}@example.invalid`;
const SUB_PREMIUM = `zzprobe-sub-premium-${STAMP}`;
const SUB_FEATURED = `zzprobe-sub-featured-${STAMP}`;
const SUB_OLD = `zzprobe-sub-old-${STAMP}`;
const SUB_NEW = `zzprobe-sub-new-${STAMP}`;
const SHOT_DIR = '/root/.hermes/profiles/swiftsoftware-ceo/cache/scratch/dirsubs-shots';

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
  const out = execFileSync('docker', ['exec', '-e', `PGPASSWORD=${DB.pass}`, DB_CONTAINER,
    'psql', '-U', DB.user, '-d', DB.name, '-At', '-F', '|', '-v', 'ON_ERROR_STOP=1',
    '-c', `SET app.service='on'; ${q}`], { encoding: 'utf8' }).trim();
  return out.split('\n').filter(l => l.trim() !== 'SET').join('\n').trim();
}

function monthAt(offsetMonths, day) {
  const now = new Date();
  return new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + offsetMonths, day, 12, 0, 0)).toISOString();
}
const NOW_ISO = new Date().toISOString();
const TODAY = NOW_ISO.slice(0, 10);

async function main() {
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  dbInit();
  const login = await api('POST', '/api/auth/login', { email: 'swiftsoftware143@yahoo.com', password: ADMIN_PW });
  if (login.status !== 200 || !login.json || !login.json.access_token) throw new Error(`admin login failed: ${login.status}`);
  const key = login.json.access_token;
  const me = await api('GET', '/api/auth/me', undefined, key);
  const tenantId = me.json && me.json.team_member && me.json.team_member.account_id;
  check('A1 signed in to a real workspace', !!tenantId && !!key, `tenant=${tenantId}`);

  const base = {
    purchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}'`)),
    subscriptions: Number(sql(`SELECT count(*) FROM subscriptions WHERE tenant_id = '${tenantId}'`)),
    products: Number(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenantId}'`)),
    contacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${tenantId}'`)),
  };

  // ── B two products + their SKU mappings ───────────────────────────────────────────────────
  const pPrem = await api('POST', '/api/products', { name: PREMIUM_NAME, price_cents: 9900, interval: 'monthly' }, key);
  const premId = (pPrem.json && (pPrem.json.product ? pPrem.json.product.id : pPrem.json.id)) || null;
  const pFeat = await api('POST', '/api/products', { name: FEATURED_NAME, price_cents: 4900, interval: 'monthly' }, key);
  const featId = (pFeat.json && (pFeat.json.product ? pFeat.json.product.id : pFeat.json.id)) || null;
  const mapIds = [];
  for (const [sku, pid, label] of [[PREMIUM_SKU, premId, 'premium'], [FEATURED_SKU, featId, 'featured']]) {
    const m = await api('POST', '/api/products/mappings', { source_app: 'multi-directory', source_sku: sku, product_id: pid }, key);
    const mid = (m.json && m.json.mapping && m.json.mapping.id) || null;
    if (mid) mapIds.push(mid);
    check(`B mapping created (${label})`, (m.status === 201 || m.status === 200) && !!mid, `status=${m.status}`);
  }
  check('B1 both products exist', !!premId && !!featId, `${premId} / ${featId}`);

  const wh = (body) => api('POST', '/api/v1/webhooks/purchase', body, null, { 'x-internal-key': INTERNAL });

  // ── C Premium monthly subscription: 6 billed cycles ───────────────────────────────────────
  const cycleResults = [];
  for (let i = 0; i < 6; i++) {
    cycleResults.push(await wh({
      source_app: 'multi-directory', tenant_id: tenantId, product: 'Premium Listing',
      sku: PREMIUM_SKU, interval: 'monthly', amount_cents: 9900,
      purchase_id: `zzprobe-prem-${i + 1}-${STAMP}`,
      event: i === 0 ? 'subscription.created' : 'subscription.renewed',
      subscription_id: SUB_PREMIUM,
      buyer: { email: CONTACT_EMAIL, first_name: 'Zzprobe', last_name: 'Subscriber' },
      occurred_at: monthAt(-5 + i, 15),
      metadata: { directory: 'probe-city' },
    }));
  }
  const contactId = cycleResults[0].json && cycleResults[0].json.contact_id;
  check('C1 six cycles processed, each linked to the subscription',
    cycleResults.every(r => r.status === 200 && r.json && r.json.purchase_recorded === true && r.json.subscription_recorded === true),
    cycleResults.map(r => `${r.status}/${r.json && r.json.purchase_recorded}/${r.json && r.json.subscription_recorded}`).join(','));
  check('C2 the first cycle answers subscription.created + product mapped',
    cycleResults[0].json && cycleResults[0].json.product_mapped === true && !!contactId,
    `contact=${contactId}`);

  const replay = await wh({
    source_app: 'multi-directory', tenant_id: tenantId, product: 'Premium Listing',
    sku: PREMIUM_SKU, interval: 'monthly', amount_cents: 9900,
    purchase_id: `zzprobe-prem-3-${STAMP}`, event: 'subscription.renewed', subscription_id: SUB_PREMIUM,
    buyer: { email: CONTACT_EMAIL }, occurred_at: monthAt(-3, 15),
  });
  const premRows = Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}' AND external_ref LIKE 'zzprobe-prem-%-${STAMP}'`));
  const premCycles = sql(`SELECT count(*) FROM purchases p JOIN subscriptions s ON s.id = p.subscription_id
                           WHERE s.tenant_id = '${tenantId}' AND s.external_ref = '${SUB_PREMIUM}'`).trim();
  check('C3 replay of a cycle writes nothing (6 rows, still 6 cycles)',
    replay.status === 200 && replay.json && replay.json.duplicate_delivery === true && premRows === 6 && premCycles === '6',
    `rows=${premRows} cycles=${premCycles} dup=${replay.json && replay.json.duplicate_delivery}`);

  // ── D read model: tenure by name ──────────────────────────────────────────────────────────
  const d1 = await api('GET', `/api/contacts/${contactId}/purchases`, undefined, key);
  const rows1 = (d1.json && d1.json.purchases) || [];
  const sum1 = (d1.json && d1.json.summary) || {};
  const subs1 = sum1.subscriptions || [];
  const premSub = subs1.find(s => s.sku === PREMIUM_SKU) || null;
  const premPurchaseRows = rows1.filter(r => r.sku === PREMIUM_SKU);
  check('D1 six purchase rows read back BY NAME, each with its own period and subscription link',
    d1.status === 200 && premPurchaseRows.length === 6 &&
      premPurchaseRows.every(r => r.product_name === PREMIUM_NAME && r.source === 'directory' &&
        !!r.subscription_id && !!r.period_start && !!r.period_end && r.period_end > r.period_start),
    `rows=${premPurchaseRows.length} first=${premPurchaseRows[0] && premPurchaseRows[0].product_name}`);
  check('D2 subscription tenure reads "<Premium> · 6 months" and is ACTIVE',
    !!premSub && premSub.status === 'active' && premSub.cycles === 6 && premSub.months === 6 &&
      premSub.tenure === `${PREMIUM_NAME} · 6 months`,
    premSub ? JSON.stringify({ status: premSub.status, cycles: premSub.cycles, months: premSub.months, tenure: premSub.tenure }) : 'missing');
  check('D3 summary: lifetime 6x9900, months_active 6, active_subscription is the Premium plan',
    sum1.lifetime_cents === 59400 && sum1.months_active === 6 &&
      !!sum1.active_subscription && sum1.active_subscription.product_name === PREMIUM_NAME &&
      sum1.active_subscription.interval === 'monthly',
    JSON.stringify({ lifetime: sum1.lifetime_cents, months_active: sum1.months_active, active: sum1.active_subscription && sum1.active_subscription.product_name }));

  // ── E Featured: create -> renew -> cancel ─────────────────────────────────────────────────
  const e1 = await wh({
    source_app: 'multi-directory', tenant_id: tenantId, product: 'Featured Listing',
    sku: FEATURED_SKU, interval: 'monthly', amount_cents: 4900,
    purchase_id: `zzprobe-feat-1-${STAMP}`, event: 'subscription.created', subscription_id: SUB_FEATURED,
    buyer: { email: CONTACT_EMAIL }, occurred_at: monthAt(0, 20),
  });
  const e2 = await wh({
    source_app: 'multi-directory', tenant_id: tenantId, product: 'Featured Listing',
    sku: FEATURED_SKU, interval: 'monthly', amount_cents: 4900,
    purchase_id: `zzprobe-feat-2-${STAMP}`, event: 'subscription.renewed', subscription_id: SUB_FEATURED,
    buyer: { email: CONTACT_EMAIL }, occurred_at: NOW_ISO,
  });
  const d2 = await api('GET', `/api/contacts/${contactId}/purchases`, undefined, key);
  const featSubRenewed = ((d2.json && d2.json.summary && d2.json.summary.subscriptions) || []).find(s => s.sku === FEATURED_SKU) || null;
  check('E1 Featured subscription: create + renewal reads 2 cycles / 2 months',
    e1.status === 200 && e2.status === 200 && !!featSubRenewed &&
      featSubRenewed.status === 'active' && featSubRenewed.cycles === 2 && featSubRenewed.months === 2 &&
      featSubRenewed.tenure === `${FEATURED_NAME} · 2 months`,
    featSubRenewed ? JSON.stringify({ status: featSubRenewed.status, cycles: featSubRenewed.cycles, tenure: featSubRenewed.tenure }) : 'missing');

  const cancelBody = {
    source_app: 'multi-directory', tenant_id: tenantId, event: 'subscription.cancelled',
    subscription_id: SUB_FEATURED, purchase_id: `zzprobe-cancel-${STAMP}`, occurred_at: NOW_ISO,
    buyer: { email: CONTACT_EMAIL },
  };
  const c1 = await wh(cancelBody);
  check('E2 cancel processed and flipped the 2 paid cycles',
    c1.status === 200 && c1.json && c1.json.status === 'processed' && c1.json.purchases_cancelled === 2,
    `status=${c1.status} flipped=${c1.json && c1.json.purchases_cancelled}`);

  const d3 = await api('GET', `/api/contacts/${contactId}/purchases`, undefined, key);
  const sum3 = (d3.json && d3.json.summary) || {};
  const rows3 = (d3.json && d3.json.purchases) || [];
  const featSubCancelled = (sum3.subscriptions || []).find(s => s.sku === FEATURED_SKU) || null;
  const featRows = rows3.filter(r => r.sku === FEATURED_SKU);
  check('E3 cancelled subscription keeps its history: "2 months, ended <date>" and status cancelled',
    !!featSubCancelled && featSubCancelled.status === 'cancelled' && featSubCancelled.end_reason === 'cancelled' &&
      featSubCancelled.ended_at && featSubCancelled.months === 2 &&
      featSubCancelled.tenure === `${FEATURED_NAME} · 2 months, ended ${TODAY}`,
    featSubCancelled ? featSubCancelled.tenure : 'missing');
  check('E4 churn shows: cancelled rows flipped, Premium still active, cancelled_cents reported',
    featRows.length === 2 && featRows.every(r => r.status === 'cancelled') &&
      sum3.cancelled_cents === 9800 && sum3.lifetime_cents === 59400 + 9800 &&
      !!sum3.active_subscription && sum3.active_subscription.product_name === PREMIUM_NAME,
    JSON.stringify({ cancelled_cents: sum3.cancelled_cents, lifetime: sum3.lifetime_cents, active: sum3.active_subscription && sum3.active_subscription.product_name }));
  const c2 = await wh(cancelBody);
  check('E5 replaying the cancel is a no-op (duplicate, nothing flipped)',
    c2.status === 200 && c2.json && c2.json.duplicate_delivery === true && c2.json.purchases_cancelled === 0,
    `dup=${c2.json && c2.json.duplicate_delivery} flipped=${c2.json && c2.json.purchases_cancelled}`);

  // ── G real Chromium on the served console ─────────────────────────────────────────────────
  const pageErrors = [];
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/dirsubs-' + STAMP],
  });
  try {
    const page = await browser.newPage();
    await page.setViewport({ width: 1440, height: 1100 });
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

    await page.evaluate((cid) => { if (typeof editContact === 'function') editContact(cid); }, contactId);
    await page.waitForFunction((p) => {
      const m = document.querySelector('.modal, .modal-body, #modalBody, [id*="modal"]');
      const t = m ? m.textContent : document.body.textContent;
      return (t || '').includes('Lifetime') && (t || '').includes(p);
    }, { timeout: 25000 }, PREMIUM_NAME).catch(() => {});

    const g1 = await page.evaluate((premName, featName) => {
      const bodies = [...document.querySelectorAll('.modal, .modal-body, #modalBody, [id*="modal"]')];
      const t = bodies.map(x => x.textContent || '').join(' ');
      const subBlock = document.getElementById('ctSubscriptions');
      const subRows = subBlock ? [...subBlock.querySelectorAll('[data-subscription]')] : [];
      return {
        hasLifetime: /Lifetime:/.test(t),
        hasPremiumTenure: t.includes(`${premName} · 6 months`),
        hasEndedTenure: t.includes(`${featName} · 2 months, ended`),
        hasCovers: t.includes('Covers'),
        subRows: subRows.map(r => ({ status: r.getAttribute('data-sub-status'), text: (r.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 80) })),
        snippet: (t.match(/Purchases.{0,260}/) || [''])[0].replace(/\s+/g, ' ').trim(),
      };
    }, PREMIUM_NAME, FEATURED_NAME);
    check('G1 contact record shows "Premium · 6 months" + the ended Featured tenure + Covers column',
      g1.hasLifetime && g1.hasPremiumTenure && g1.hasEndedTenure && g1.hasCovers &&
        g1.subRows.some(r => r.status === 'active') && g1.subRows.some(r => r.status === 'cancelled'),
      JSON.stringify(g1.subRows));
    await page.screenshot({ path: `${SHOT_DIR}/g1-contact-subscriptions-${STAMP}.png`, fullPage: false });
    check('G2 no uncaught page error', pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  } finally {
    await browser.close();
  }

  // ── F upgrade as a replacing subscription ─────────────────────────────────────────────────
  const f1 = await wh({
    source_app: 'multi-directory', tenant_id: tenantId, product: 'Featured Listing',
    sku: FEATURED_SKU, interval: 'monthly', amount_cents: 4900,
    purchase_id: `zzprobe-old-1-${STAMP}`, event: 'subscription.created', subscription_id: SUB_OLD,
    buyer: { email: CONTACT_EMAIL }, occurred_at: monthAt(-1, 10),
  });
  const f2 = await wh({
    source_app: 'multi-directory', tenant_id: tenantId, product: 'Premium Listing',
    sku: PREMIUM_SKU, interval: 'monthly', amount_cents: 9900,
    purchase_id: `zzprobe-new-1-${STAMP}`, event: 'subscription.created', subscription_id: SUB_NEW,
    replaces_subscription_id: SUB_OLD,
    buyer: { email: CONTACT_EMAIL }, occurred_at: monthAt(0, 10),
  });
  const d4 = await api('GET', `/api/contacts/${contactId}/purchases`, undefined, key);
  const sum4 = (d4.json && d4.json.summary) || {};
  const rows4 = (d4.json && d4.json.purchases) || [];
  const oldSub = (sum4.subscriptions || []).find(s => s.sku === FEATURED_SKU && s.status === 'cancelled' && s.end_reason === 'replaced') || null;
  const oldRow = rows4.find(r => r.external_ref === `zzprobe-old-1-${STAMP}`) || null;
  const newSub = (sum4.subscriptions || []).find(s => s.sku === PREMIUM_SKU && s.status === 'active' && s.started_at && new Date(s.started_at).toISOString().slice(0, 10) === monthAt(0, 10).slice(0, 10)) || null;
  check('F1 replacing subscription closes the older one (end_reason replaced) and flips its row',
    f1.status === 200 && f2.status === 200 && !!oldSub && !!oldRow && oldRow.status === 'cancelled' && !!newSub,
    JSON.stringify({ old: oldSub && oldSub.tenure, oldRow: oldRow && oldRow.status, new: !!newSub }));

  // ── Z cleanup (exact ids only) ────────────────────────────────────────────────────────────
  const tagNames = [`${PREMIUM_NAME} Customer`, `${FEATURED_NAME} Customer`].map(n => n.replace(/'/g, "''"));
  let cleanup = `DELETE FROM purchases WHERE tenant_id = '${tenantId}' AND contact_id = '${contactId}';` +
    `DELETE FROM subscriptions WHERE tenant_id = '${tenantId}' AND contact_id = '${contactId}';` +
    tagNames.map(n => `DELETE FROM tag_assignments WHERE tag_id IN (SELECT id FROM tags WHERE tenant_id = '${tenantId}' AND name = '${n}');` +
      `DELETE FROM tags WHERE tenant_id = '${tenantId}' AND name = '${n}';`).join('') +
    `DELETE FROM contacts WHERE tenant_id = '${tenantId}' AND id = '${contactId}';`;
  for (const mid of mapIds) cleanup += `DELETE FROM product_mappings WHERE tenant_id = '${tenantId}' AND id = '${mid}';`;
  for (const pid of [premId, featId]) if (pid) cleanup += `DELETE FROM products WHERE tenant_id = '${tenantId}' AND id = '${pid}';`;
  sql(cleanup);
  const left = {
    purchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${tenantId}'`)),
    subscriptions: Number(sql(`SELECT count(*) FROM subscriptions WHERE tenant_id = '${tenantId}'`)),
    products: Number(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenantId}'`)),
    contacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${tenantId}'`)),
  };
  check('Z1 probe purchases, subscriptions, products, mappings, contact removed; counts back to baseline',
    JSON.stringify(left) === JSON.stringify(base), `base=${JSON.stringify(base)} after=${JSON.stringify(left)}`);

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}

main().catch(e => { console.error('HARNESS ERROR:', (e && e.stack) || e); process.exit(2); });
