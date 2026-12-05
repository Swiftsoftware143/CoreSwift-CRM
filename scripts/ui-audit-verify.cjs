#!/usr/bin/env node
/**
 * ui-audit-verify.cjs — post-fix live proof for kanban t_f621aa30.
 * Checks, on the LIVE host, the four things the audit changed:
 *   V1 Workspace accent: the console paints its own brand colour, not stock indigo.
 *   V2 Tasks: the hot-lead bar resolves (no stranded "Loading…").
 *   V3 Deals vs Pipelines: each door is titled with its own name, and the Deal fields panel is filled on BOTH.
 *   V4 A destructive control asks in words (a confirm dialog appears; dismissed, nothing deleted).
 * Prints PASS/FAIL per line and a screenshot for sign-off.
 */
'use strict';
const fs = require('fs');
const puppeteer = require('puppeteer');
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const SHOT = '/opt/swift/docs/ui-audit-2026-12-05-shots/coreswift/verify';
fs.mkdirSync(SHOT, { recursive: true });
const sleep = ms => new Promise(r => setTimeout(r, ms));
const out = [];
const check = (n, ok, d) => { out.push(`${ok ? 'PASS' : 'FAIL'}  ${n}${d ? '  [' + d + ']' : ''}`); };

(async () => {
  const b = await puppeteer.launch({ headless: 'new', executablePath: '/usr/bin/chromium', args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  const p = await b.newPage();
  await p.setViewport({ width: 1500, height: 1000 });
  const errs = [];
  p.on('pageerror', e => errs.push(String(e.message).slice(0, 160)));
  p.on('console', m => { if (m.type() === 'error') errs.push(m.text().slice(0, 160)); });
  await p.goto('https://app.coreswiftcrm.com/login', { waitUntil: 'domcontentloaded' });
  await p.evaluate((t, u) => { localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u)); localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1'); }, TOKEN, USER);
  await p.goto('https://app.coreswiftcrm.com/?tab=dashboard', { waitUntil: 'domcontentloaded' });
  await p.waitForFunction(() => { const a = document.getElementById('appWrap'); return a && getComputedStyle(a).display !== 'none'; }, { timeout: 20000 });
  await sleep(4000);

  // V1 accent
  const accent = await p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim());
  check('V1 console accent is the workspace colour (#990705), not stock indigo', /^#990705$/i.test(accent), accent);
  const btnBg = await p.evaluate(() => { const b = document.querySelector('#mainContent .btn-primary'); return b ? getComputedStyle(b).backgroundColor : 'none'; });
  check('V1 a primary button paints that colour', btnBg === 'rgb(153, 7, 5)', btnBg);
  await p.screenshot({ path: SHOT + '/dashboard-branded.png' });

  // V2 tasks bar
  await p.evaluate(() => switchTab('tasks'));
  await sleep(4500);
  const bar = await p.evaluate(() => (document.getElementById('leadTaskBar') || {}).innerText || '');
  check('V2 hot-lead bar resolved (no "Loading the hot-lead bar...")', bar.length > 0 && !/Loading the hot-lead bar/.test(bar), bar.replace(/\s+/g, ' ').trim().slice(0, 80));
  await p.screenshot({ path: SHOT + '/tasks.png' });

  // V3 titles + fields on both doors
  await p.evaluate(() => switchTab('deals'));
  await sleep(4000);
  const dealsTitle = await p.evaluate(() => ((document.querySelector('#mainContent .page-header h2') || {}).innerText || '').trim());
  const dealsFields = await p.evaluate(() => ((document.getElementById('dlFieldsWrap') || {}).innerText || '').trim().length);
  check('V3 Deals door is titled "Deals"', dealsTitle === 'Deals', dealsTitle);
  check('V3 Deals door fills the Deal fields panel', dealsFields > 20, String(dealsFields));
  await p.screenshot({ path: SHOT + '/deals.png' });
  await p.evaluate(() => switchTab('pipelines'));
  await sleep(4000);
  const plTitle = await p.evaluate(() => ((document.querySelector('#mainContent .page-header h2') || {}).innerText || '').trim());
  const plFields = await p.evaluate(() => ((document.getElementById('dlFieldsWrap') || {}).innerText || '').trim().length);
  check('V3 Pipelines door keeps its own title', /Pipelines/.test(plTitle), plTitle);
  check('V3 Pipelines door ALSO fills the Deal fields panel', plFields > 20, String(plFields));
  await p.screenshot({ path: SHOT + '/pipelines.png' });

  // V4 a destructive control asks first
  await p.evaluate(() => switchTab('contacts'));
  await sleep(4000);
  let asked = false, msg = '';
  p.once('dialog', async d => { msg = d.message(); asked = /delete this contact/i.test(d.message()); await d.dismiss(); });
  await p.evaluate(() => {
    const mc = document.getElementById('mainContent');
    const btn = [...mc.querySelectorAll('button')].find(b => /^delete$/i.test((b.innerText || '').trim()) || /delete this contact/i.test(b.getAttribute('title') || ''));
    if (btn) btn.click();
  });
  await sleep(1200);
  check('V4 a contact Delete asks in words first (dialog seen, dismissed, nothing deleted)', asked, msg.slice(0, 70));

  check('V5 no uncaught console error during the walk', errs.length === 0, errs.slice(0, 2).join(' | '));
  fs.writeFileSync(SHOT + '/verify.txt', out.join('\n') + '\n');
  console.log(out.join('\n'));
  await b.close();
})().catch(e => { console.error('FATAL', e); process.exit(1); });
