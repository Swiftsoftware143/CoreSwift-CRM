#!/usr/bin/env node
/**
 * proof-lead-source-ui.cjs — kanban t_63ea8a37. The UI door of the lead-routing contract, proved in
 * real Chromium against the live tenant console: the Add Contact modal renders the ONE source
 * vocabulary as a picker, the chosen value is what reaches the server, and the server stores it as
 * `Source: <Label>` plus the matching tag (and puts the card on All Prospects).
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/proof-lead-source-ui.cjs
 * Signs in with the standing console-boot fixture; removes the contact it creates.
 */
'use strict';
const fs = require('fs');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const FX = JSON.parse(fs.readFileSync('/opt/swift/harness/console-boot-session.json', 'utf8')).coreswift;
const BASE = FX.login_url.split('/api/')[0].replace(/\/$/, '');
const EMAIL = `dana.leadsourceui${Date.now().toString(36)}@leadbank.test`;
const EXPECTED = ['Facebook', 'Instagram', 'Google', 'LinkedIn', 'TikTok', 'YouTube', 'QR',
  'Web-to-Lead', 'Import', 'Inbound Email', 'Booking', 'Purchase', 'Referral', 'Manual', 'API', 'Other'];
let fails = 0;
const ok = (n, d) => console.log(`  PASS  ${n}` + (d ? ` — ${d}` : ''));
const bad = (n, d) => { fails++; console.log(`  FAIL  ${n}` + (d ? ` — ${d}` : '')); };

async function login() {
  const res = await fetch(FX.login_url, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ email: FX.email, password: FX.password }),
  });
  const body = await res.json();
  return body.token || body.access_token || (body.data && body.data.token);
}

(async () => {
  const token = await login();
  if (!token) { bad('fixture sign-in'); process.exit(1); }
  ok('signed in as the console-boot fixture');

  const browser = await puppeteer.launch({
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage'], headless: 'new',
  });
  try {
    const page = await browser.newPage();
    await page.evaluateOnNewDocument(t => localStorage.setItem('crm_token', t), token);
    const errors = [];
    page.on('pageerror', e => errors.push(String(e)));
    await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 60000 });
    await page.waitForFunction(() => typeof window.showAddContactModal === 'function', { timeout: 30000 });
    await page.evaluate(() => window.showAddContactModal());
    await page.waitForSelector('#ctAddSource', { timeout: 15000 });

    const labels = await page.$$eval('#ctAddSource option', os => os.map(o => o.value));
    const missing = EXPECTED.filter(l => !labels.includes(l));
    if (!missing.length) ok('the Add Contact form offers the ONE source vocabulary', `${labels.length} options`);
    else bad('the Add Contact form offers the ONE source vocabulary', `missing ${missing.join(',')}`);

    const selected = await page.$eval('#ctAddSource', el => el.value);
    if (selected === 'Manual') ok('it starts on Manual (a person typed the contact in)');
    else bad('it starts on Manual (a person typed the contact in)', selected);

    await page.select('#ctAddSource', 'Facebook');
    await page.type('#ctAddFirst', 'Lead Source');
    await page.type('#ctAddLast', 'UI Proof');
    await page.type('#ctAddEmail', EMAIL);
    await page.click('[data-ops="contact-create"]');
    await new Promise(r => setTimeout(r, 2500));

    const res = await fetch(`${BASE}/api/contacts/search?q=${encodeURIComponent(EMAIL)}`, {
      headers: { Authorization: 'Bearer ' + token },
    });
    const body = await res.json();
    const row = (body.contacts || body || []).find(c => (c.email || '').toLowerCase() === EMAIL);
    if (!row) { bad('the form created the contact through POST /api/contacts'); }
    else {
      ok('the form created the contact through POST /api/contacts', row.id);
      // kanban t_6c5be527: the COLUMN is the vocabulary label, the TAG carries `Source: <Label>`.
      if (row.source === 'Facebook') ok('the card stores the bare channel label', row.source);
      else bad('the card stores the bare channel label', String(row.source));
      const tags = await (await fetch(`${BASE}/api/tags/entity/contact/${row.id}`, {
        headers: { Authorization: 'Bearer ' + token },
      })).json();
      const names = (tags.tags || []).map(t => t.name);
      if (names.includes('Source: Facebook') && names.includes('Prospect'))
        ok('the card carries Source: Facebook and Prospect', names.join(','));
      else bad('the card carries Source: Facebook and Prospect', names.join(','));
    }
    if (!errors.length) ok('no uncaught page error while using the control');
    else bad('no uncaught page error while using the control', errors[0]);
  } finally {
    await browser.close();
    // Resolve the DB from the app's env file when the caller did not export it: a proof that
    // cannot delete the row it made leaves probe residue in a live workspace (measured once).
    let dsn = process.env.DATABASE_URL;
    if (!dsn) {
      const line = fs.readFileSync('/etc/swift/env/coreswift.env', 'utf8')
        .split('\n').find(l => l.startsWith('DATABASE_URL='));
      if (line) dsn = line.slice('DATABASE_URL='.length).trim().replace(/^["']|["']$/g, '');
    }
    const pw = dsn && dsn.match(/:\/\/[^:]+:([^@]*)@/);
    execFileSync('psql', [dsn, '-Atc',
      `DELETE FROM contacts WHERE email = '${EMAIL}';`],
      { stdio: 'ignore', env: { ...process.env, PGPASSWORD: pw ? decodeURIComponent(pw[1]) : process.env.PGPASSWORD } });
  }
  console.log(fails ? `\n${fails} check(s) failed` : '\nUI door: all checks passed');
  process.exit(fails ? 1 : 0);
})();
