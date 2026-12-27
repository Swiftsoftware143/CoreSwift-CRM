#!/usr/bin/env node
/**
 * zaarhub-tag-map-proof.cjs — kanban t_ae4495b2 (2026-12-27)
 *
 * Proves David's approved ZaarHub SKU→tag map (bus seq 10217) in the CoreSwift TAG CATALOGUE,
 * live on the deployed app:
 *   A  the ZaarHub workspace's tag list (GET /api/tags, impersonated through the admin door):
 *        - all 17 approved names present
 *        - ZERO `Product:` / `Service:` names (in that workspace and in the whole database)
 *        - the retired sponsor variants absent, the 11 canonical `<XX> - Sponsor` + the
 *          `- Sponsor Lead` family present and untouched
 *        - no `ZaarHub - … Customer` spelling anywhere
 *   B  the sponsor merge: `Palm Bay - Sponsor`'s two contacts now sit on `PB - Sponsor`, the old
 *      tag is gone, the `Palm Bay - Sponsors` dynamic list gains them on Evaluate, and the booking
 *      capture templates no longer mint the city-name form
 *   C  the purchase path (POST /api/v1/webhooks/purchase):
 *        - an approved family label is stamped VERBATIM (one family tag, never `… Customer`)
 *        - read back BY NAME: the contact's tags + the ledger row's product name
 *        - no new tag is created for a sale the catalogue already knows
 *        - an explicit `tag` names the tag outright (the checkout path's lever)
 *        - a seller-SKU sale with a bare plan label stamps NO tag at all
 *        - the legacy `<Product> Customer` vocabulary is unchanged for a no-SKU purchase
 *        - a family tag ABSENT from the workspace is created there (and only there)
 *   D  real Chromium on the served console, workspace = ZaarHub: the Tags screen shows the
 *      approved names and none of the retired ones (screenshot)
 *   Z  every probe row removed; counts back to baseline
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/zaarhub-tag-map-proof.cjs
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
const SHOT_DIR = '/root/.hermes/profiles/swiftsoftware-ceo/cache/scratch/tagmap-shots';

const APPROVED = [
  'ZaarHub - Ad Zone', 'ZaarHub - Ad: Website Top Banner', 'ZaarHub - Ad: Website Sidebar',
  'ZaarHub - Ad: Email Top', 'ZaarHub - Ad: Email Middle', 'ZaarHub - Ad: Email Footer',
  'ZaarHub - Blog Article', 'ZaarHub - Game Sponsor', 'ZaarHub - Sponsored Post',
  'ZaarHub - Sponsored Listing', 'ZaarHub - Featured Listing', 'ZaarHub - Premium Listing',
  'ZaarHub - Full Takeover', 'ZaarHub - Network Pack - Standard', 'ZaarHub - Network Pack - Premium',
  'Directory Listing - Claimed (Free)', 'Newsletter Subscription (Free)',
];
const CANON = ['AP', 'BR', 'HW', 'LN', 'OR', 'PB', 'PC', 'PP', 'SC', 'SP', 'WG'].map(c => `${c} - Sponsor`);
const RETIRED = [
  'Palm Bay - Sponsor', 'Palm Bay Sponsor', 'Active Sponsor', 'Sponsor-Active', 'Sponsor-Lapsed',
  'Sponsor', 'Founding Sponsor', 'apopka-sponsors', 'boca-raton-sponsors', 'hollywood-sponsors',
  'lake-nona-sponsors', 'palm-bay-sponsors', 'palm-coast-sponsors', 'pompano-beach-sponsors',
  'st-cloud-sponsors', 'st-petersburg-sponsors', 'winter-garden-sponsors', 'ap-sponsor-zh',
  'pb-sponsor-zh', 'zwd-sponsor-zh',
];
const MERGED_EMAILS = ['dana.whitfield@zaarhub.com', 'owner@albert-tire.com'];

const PURCHASE_1 = `zzprobe-tagmap-${STAMP}-1`;
const PURCHASE_2 = `zzprobe-tagmap-${STAMP}-2`;
const PURCHASE_3 = `zzprobe-tagmap-${STAMP}-3`;
const PURCHASE_4 = `zzprobe-tagmap-${STAMP}-4`;
const EMAIL_1 = `zzprobe+tagmap1-${STAMP}@example.invalid`;
const EMAIL_2 = `zzprobe+tagmap2-${STAMP}@example.invalid`;
const EMAIL_3 = `zzprobe+tagmap3-${STAMP}@example.invalid`;
const EMAIL_4 = `zzprobe+tagmap4-${STAMP}@example.invalid`;
const PROBE_TAG = `ZaarHub - ZZPROBE Tagmap ${STAMP}`;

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
  return out.split('\n').filter(l => l.trim() !== 'SET').join('\n').trim();
}

function whBody(base) { return Object.assign({ source_app: 'multidirectory', interval: 'monthly', amount_cents: 4900 }, base); }
function whPost(body) {
  return api('POST', '/api/v1/webhooks/purchase', whBody(body), undefined, { 'x-internal-key': INTERNAL });
}
function tagNames(res) {
  const j = res.json;
  const list = Array.isArray(j) ? j : (j && (j.tags || j.data || j.items)) || [];
  return list.map(t => t.name).filter(Boolean);
}

async function main() {
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  dbInit();

  // ── A ── the workspace + the catalogue ─────────────────────────────────────────────────────
  const zh = sql("SELECT id FROM tenants WHERE slug = 'zaarhub'");
  if (!zh) throw new Error('no zaarhub workspace');
  const login = await api('POST', '/api/auth/login', { email: 'swiftsoftware143@yahoo.com', password: ADMIN_PW });
  if (login.status !== 200 || !login.json || !login.json.access_token) throw new Error(`admin login failed: ${login.status}`);
  const adminKey = login.json.access_token;
  const me = await api('GET', '/api/auth/me', undefined, adminKey);
  const ownerTenant = me.json && me.json.team_member && me.json.team_member.account_id;
  const imp = await api('POST', '/api/admin/impersonate', { tenant_id: zh }, adminKey);
  const zhKey = imp.json && imp.json.impersonation_token;
  check('A1 impersonated the ZaarHub workspace through the admin door', !!zhKey, `tenant=${zh}`);

  const baseline = {
    zhTags: Number(sql(`SELECT count(*) FROM tags WHERE tenant_id = '${zh}'`)),
    zhContacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${zh}'`)),
    zhPurchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${zh}'`)),
    ownerContacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${ownerTenant}'`)),
  };

  const tg = await api('GET', '/api/tags', undefined, zhKey);
  const names = tagNames(tg);
  const baseNames = new Set(names);
  check('A2 the ZaarHub workspace tag list loads', tg.status === 200 && names.length > 0, `status=${tg.status} names=${names.length}`);

  const missingApproved = APPROVED.filter(n => !names.includes(n));
  check('A3 all 17 approved names are in the workspace tag list', missingApproved.length === 0, missingApproved.join(', ') || '17/17');

  const prefixBad = names.filter(n => /^(product|service)\s*:/i.test(n));
  const prefixBadAll = sql("SELECT count(*) FROM tags WHERE name ~* '(^|[^a-z])(product|service)[[:space:]]*:'");
  check('A4 ZERO Product:/Service: tags (workspace list + whole database)', prefixBad.length === 0 && prefixBadAll === '0',
    `list=${prefixBad.length} db=${prefixBadAll}`);

  const retiredLeft = RETIRED.filter(n => names.includes(n));
  const retiredInDb = sql("SELECT count(*) FROM tags WHERE lower(name) IN ('palm bay sponsor','active sponsor','sponsor-active','sponsor-lapsed','sponsor','founding sponsor') OR name ~* '-sponsors$' OR name ~* '-sponsor-zh$'");
  check('A5 the retired sponsor variants are gone', retiredLeft.length === 0 && retiredInDb === '0',
    `list=${retiredLeft.join(', ') || 'none'} db=${retiredInDb}`);

  const canonMissing = CANON.filter(n => !names.includes(n));
  const leadCount = names.filter(n => /- Sponsor Lead$/.test(n)).length;
  const bareLead = names.includes('Sponsor Lead');
  check('A6 the 11 canonical <XX> - Sponsor tags and the - Sponsor Lead family are intact',
    canonMissing.length === 0 && leadCount === 11 && bareLead, `missing=${canonMissing.join(', ') || 'none'} leads=${leadCount} bareLead=${bareLead}`);

  const custNames = names.filter(n => /^ZaarHub - .* Customer$/.test(n));
  check('A7 no `ZaarHub - … Customer` spelling anywhere', custNames.length === 0, custNames.join(', ') || 'none');

  // ── B ── the sponsor merge + the booking capture templates ───────────────────────────────────
  const merged = sql(`SELECT t.name FROM tag_assignments a JOIN tags t ON t.id = a.tag_id JOIN contacts c ON c.id = a.entity_id
                       WHERE t.tenant_id = '${zh}' AND c.tenant_id = '${zh}' AND t.name = 'PB - Sponsor'
                         AND lower(c.email) IN ('dana.whitfield@zaarhub.com','owner@albert-tire.com') ORDER BY 1`);
  const mergedNames = merged ? merged.split('\n').filter(Boolean) : [];
  check('B1 PB - Sponsor holds the two contacts merged off `Palm Bay - Sponsor`', mergedNames.length === 2, mergedNames.join(', '));

  const oldTag = sql("SELECT count(*) FROM tags WHERE name = 'Palm Bay - Sponsor'");
  const oldAssign = sql("SELECT count(*) FROM tag_assignments a JOIN tags t ON t.id = a.tag_id WHERE t.name = 'Palm Bay - Sponsor'");
  check('B2 the old `Palm Bay - Sponsor` tag and its assignments are gone', oldTag === '0' && oldAssign === '0', `tag=${oldTag} assignments=${oldAssign}`);

  const listId = sql(`SELECT id FROM lists WHERE tenant_id = '${zh}' AND name = 'Palm Bay - Sponsors'`);
  const ev = await api('POST', `/api/lists/${listId}/evaluate`, {}, zhKey);
  const members = sql(`SELECT lower(c.email) FROM list_members m JOIN contacts c ON c.id = m.contact_id WHERE m.list_id = '${listId}'`);
  const memberEmails = members ? members.split('\n') : [];
  check('B3 the `Palm Bay - Sponsors` dynamic list gains both merged contacts on Evaluate',
    ev.status === 200 && MERGED_EMAILS.every(e => memberEmails.includes(e)),
    `status=${ev.status} members=${memberEmails.length}`);

  const oldTpl = sql("SELECT count(*) FROM booking_calendar_capture_tags WHERE template ~* '^(Apopka|Boca Raton|Hollywood|Lake Nona|Orlando|Palm Bay|Palm Coast|Pompano Beach|St\\. Cloud|St\\. Petersburg|Winter Garden) - Sponsor$'");
  const newTpl = sql("SELECT count(*) FROM booking_calendar_capture_tags WHERE template ~ '^[A-Z]{2} - Sponsor$'");
  const oldLegacy = sql("SELECT count(*) FROM booking_calendars WHERE lower(btrim(COALESCE(sponsor_tag,''))) ~ '^(apopka|boca raton|hollywood|lake nona|orlando|palm bay|palm coast|pompano beach|st\\. cloud|st\\. petersburg|winter garden) - sponsor$'");
  check('B4 the ad-slot booking capture now names <XX> - Sponsor (10 templates, 0 city-name, 0 legacy echo)',
    oldTpl === '0' && newTpl === '10' && oldLegacy === '0', `old=${oldTpl} new=${newTpl} legacy=${oldLegacy}`);

  // ── C ── the purchase path ──────────────────────────────────────────────────────────────────
  const c1 = await whPost({
    tenant_id: zh, product: 'ZaarHub - Ad Zone', sku: 'ad_zone', purchase_id: PURCHASE_1,
    buyer: { email: EMAIL_1, first_name: 'ZZPROBE', last_name: 'Tagmap AdZone' },
  });
  check('C1 an approved family sale stamps the family tag VERBATIM (never `… Customer`)',
    c1.status === 200 && c1.json && c1.json.tag === 'ZaarHub - Ad Zone' && c1.json.tag_applied === true && c1.json.purchase_recorded === true,
    `status=${c1.status} tag=${c1.json && c1.json.tag} applied=${c1.json && c1.json.tag_applied} recorded=${c1.json && c1.json.purchase_recorded}`);

  const contactId1 = c1.json && (c1.json.contact_id || c1.json.contact && c1.json.contact.id);
  const contactTags = sql(`SELECT t.name FROM tag_assignments a JOIN tags t ON t.id = a.tag_id WHERE a.entity_id = '${contactId1}' AND a.entity_type = 'contact'`);
  const ct = contactTags ? contactTags.split('\n') : [];
  const ledger = await api('GET', `/api/contacts/${contactId1}/purchases`, undefined, zhKey);
  const rows = ledger.json && (ledger.json.purchases || ledger.json.items || ledger.json);
  const firstRow = Array.isArray(rows) ? rows[0] : null;
  const hasFamily = ct.includes('ZaarHub - Ad Zone');
  const hasCustomerCopy = ct.some(n => /Customer$/.test(n));
  check('C2 read back BY NAME: the contact carries the approved family tag (no `… Customer` copy) and the ledger row names the family',
    hasFamily && !hasCustomerCopy && firstRow && firstRow.product_name === 'ZaarHub - Ad Zone',
    `tags=${ct.join(',')} ledger=${firstRow && firstRow.product_name}`);

  const namesAfter1 = tagNames(await api('GET', '/api/tags', undefined, zhKey));
  const newAfter1 = namesAfter1.filter(n => !baseNames.has(n));
  const badNew = newAfter1.filter(n => !/^Source: /.test(n));
  check('C3 the sale minted no tag of its own (the approved catalogue already holds it; only the buyer-source tag may appear)',
    badNew.length === 0 && newAfter1.length <= 1, `new=${newAfter1.join(',') || 'none'}`);

  const c4 = await whPost({
    tenant_id: zh, product: 'Featured', sku: 'zaarhub-featured', tag: 'ZaarHub - Featured Listing',
    purchase_id: PURCHASE_2, buyer: { email: EMAIL_2, first_name: 'ZZPROBE', last_name: 'Tagmap Featured' },
  });
  const tg2 = await api('GET', '/api/tags', undefined, zhKey);
  const names2 = tagNames(tg2);
  check('C4 an explicit `tag` names the tag outright (product label `Featured` does not leak)',
    c4.status === 200 && c4.json && c4.json.tag === 'ZaarHub - Featured Listing' && c4.json.tag_applied === true &&
      !names2.includes('Featured') && !names2.includes('Featured Customer'),
    `tag=${c4.json && c4.json.tag} leaked=${names2.filter(n => /^Featured/.test(n)).join(',') || 'none'}`);

  const c5 = await whPost({
    tenant_id: zh, product: 'Featured', sku: 'zaarhub-featured', purchase_id: PURCHASE_3,
    buyer: { email: EMAIL_3, first_name: 'ZZPROBE', last_name: 'Tagmap NoTag' },
  });
  const zhTagsAfter3 = Number(sql(`SELECT count(*) FROM tags WHERE tenant_id = '${zh}'`));
  check('C5 a seller-SKU sale with a bare plan label stamps NO tag and mints nothing',
    c5.status === 200 && c5.json && c5.json.tag === '' && c5.json.tag_applied === false && zhTagsAfter3 === namesAfter1.length,
    `tag='${c5.json && c5.json.tag}' applied=${c5.json && c5.json.tag_applied} tags=${zhTagsAfter3}`);

  const c6 = await api('POST', '/api/v1/webhooks/purchase', {
    source_app: 'coreswift', tenant_id: ownerTenant, product: 'CoreSwift', event: 'purchase.completed',
    purchase_id: PURCHASE_4, buyer: { email: EMAIL_4, first_name: 'ZZPROBE', last_name: 'Tagmap Legacy' },
  }, undefined, { 'x-internal-key': INTERNAL });
  check('C6 the legacy `<Product> Customer` vocabulary is unchanged for a no-SKU sale',
    c6.status === 200 && c6.json && c6.json.tag === 'CoreSwift Customer' && c6.json.tag_applied === true,
    `tag=${c6.json && c6.json.tag} applied=${c6.json && c6.json.tag_applied}`);

  const c7 = await whPost({
    tenant_id: zh, product: PROBE_TAG, sku: `zzprobe_tagmap_${STAMP}`, purchase_id: `${PURCHASE_1}-c7`,
    buyer: { email: `zzprobe+tagmap5-${STAMP}@example.invalid`, first_name: 'ZZPROBE', last_name: 'Tagmap New' },
  });
  const tg3 = await api('GET', '/api/tags', undefined, zhKey);
  const names3 = tagNames(tg3);
  const inOwner = sql(`SELECT count(*) FROM tags WHERE tenant_id = '${ownerTenant}' AND name = '${PROBE_TAG.replace(/'/g, "''")}'`);
  check('C7 a family tag ABSENT from the workspace is created there, per workspace (not anywhere else)',
    c7.status === 200 && c7.json && c7.json.tag === PROBE_TAG && c7.json.tag_applied === true &&
      names3.includes(PROBE_TAG) && inOwner === '0',
    `tag=${c7.json && c7.json.tag} inList=${names3.includes(PROBE_TAG)} inOwner=${inOwner}`);

  // ── D ── real Chromium on the served console, workspace = ZaarHub ──────────────────────────
  const pageErrors = [];
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/tagmap-' + STAMP],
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
    // The app's own "Switch business" session: the impersonation token the admin door minted.
    await page.evaluate((tok) => {
      localStorage.setItem('crm_token', tok);
      localStorage.removeItem('crm_user');
      localStorage.removeItem('crm_workspace');
      localStorage.removeItem('crm_refresh');
    }, zhKey);
    await page.goto(`http://${HOST}/?tab=tags`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForFunction(() => {
      const el = document.getElementById('tagsTable');
      return el && /ZaarHub - Ad Zone/.test(el.textContent || '');
    }, { timeout: 30000 }).catch(() => {});
    const d1 = await page.evaluate(() => {
      const el = document.getElementById('tagsTable');
      const t = el ? (el.textContent || '') : (document.body.textContent || '');
      return {
        hasAdZone: t.includes('ZaarHub - Ad Zone'),
        hasFeatured: t.includes('ZaarHub - Featured Listing'),
        hasLegacyCustomer: /ZaarHub - .* Customer/.test(t),
        hasRetired: /Active Sponsor|Sponsor-Lapsed|Founding Sponsor|Palm Bay Sponsor/.test(t),
        hasProductPrefix: /\bProduct:|\bService:/.test(t),
        snippet: (t.match(/ZaarHub - Ad Zone.{0,60}/) || [''])[0].replace(/\s+/g, ' ').trim(),
      };
    });
    check('D1 the served Tags screen (ZaarHub workspace) shows the approved names and no retired/Product: name',
      d1.hasAdZone && d1.hasFeatured && !d1.hasLegacyCustomer && !d1.hasRetired && !d1.hasProductPrefix, JSON.stringify(d1));
    await page.screenshot({ path: `${SHOT_DIR}/d1-zaarhub-tags-${STAMP}.png`, fullPage: false });
    check('D2 no uncaught page error', pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  } finally {
    await browser.close();
  }

  // ── Z ── cleanup: every probe row removed, counts back to baseline ────────────────────────
  const probeEmails = [EMAIL_1, EMAIL_2, EMAIL_3, EMAIL_4, `zzprobe+tagmap5-${STAMP}@example.invalid`]
    .map(e => `'${e}'`).join(',');
  const probeContacts = sql(`SELECT id FROM contacts WHERE lower(email) IN (${probeEmails})`);
  if (probeContacts) {
    const ids = probeContacts.split('\n').map(x => `'${x}'`).join(',');
    sql(`DELETE FROM tag_assignments WHERE entity_type = 'contact' AND entity_id IN (${ids})`);
    sql(`DELETE FROM list_members WHERE contact_id IN (${ids})`);
    sql(`DELETE FROM purchases WHERE tenant_id IN ('${zh}','${ownerTenant}') AND (external_ref LIKE 'zzprobe-tagmap-${STAMP}%' OR contact_id IN (${ids}))`);
    sql(`DELETE FROM inbound_webhook_events WHERE tenant_id IN ('${zh}','${ownerTenant}') AND event_payload->>'purchase_id' LIKE 'zzprobe-tagmap-${STAMP}%'`);
    sql(`DELETE FROM contacts WHERE id IN (${ids})`);
  }
  sql(`DELETE FROM tag_assignments a USING tags t WHERE a.tag_id = t.id AND t.name = '${PROBE_TAG.replace(/'/g, "''")}'`);
  sql(`DELETE FROM tags WHERE name = '${PROBE_TAG.replace(/'/g, "''")}'`);
  // The probe's own purchase mints `Source: Purchase` in the workspace (the buyer-source rule, not a
  // product tag). When the workspace did not already hold it, take it back out so the catalogue is
  // exactly as found.
  if (!baseNames.has('Source: Purchase')) {
    sql(`DELETE FROM tag_assignments a USING tags t WHERE a.tag_id = t.id AND t.tenant_id = '${zh}' AND t.name = 'Source: Purchase'`);
    sql(`DELETE FROM tags WHERE tenant_id = '${zh}' AND name = 'Source: Purchase'`);
  }
  sql(`DELETE FROM audit_logs WHERE tenant_id IN ('${zh}','${ownerTenant}') AND action = 'contact.purchase_sync' AND changes->>'purchase_id' LIKE 'zzprobe-tagmap-${STAMP}%'`);

  const after = {
    zhTags: Number(sql(`SELECT count(*) FROM tags WHERE tenant_id = '${zh}'`)),
    zhContacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${zh}'`)),
    zhPurchases: Number(sql(`SELECT count(*) FROM purchases WHERE tenant_id = '${zh}'`)),
    ownerContacts: Number(sql(`SELECT count(*) FROM contacts WHERE tenant_id = '${ownerTenant}'`)),
  };
  check('Z1 probe rows removed, counts back to baseline',
    JSON.stringify(after) === JSON.stringify(baseline), `${JSON.stringify(baseline)} -> ${JSON.stringify(after)}`);

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join(' | ')); process.exit(1); }
}

main().catch(e => { console.error('PROOF ERROR:', e && e.stack || e); process.exit(1); });
