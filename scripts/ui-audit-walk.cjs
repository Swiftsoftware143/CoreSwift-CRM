#!/usr/bin/env node
/**
 * ui-audit-walk.cjs — kanban t_f621aa30 (David, 2026-12-05).
 * Walk every logged-in console screen AS A USER and record what happened.
 *
 * For each screen: load /?tab=<id>, let it settle, then record
 *   - does it render (visible text, not the login card, not a blank panel)
 *   - console errors / page errors / failed API responses
 *   - visible control census (buttons, inputs, selects, table rows)
 *   - stuck "Loading…" or placeholder / coming-soon panels
 *   - a screenshot
 *
 * Usage: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/ui-audit-walk.cjs [outdir]
 */
'use strict';
const fs = require('fs');
const path = require('path');
const puppeteer = require('puppeteer');

const HOST = 'https://app.coreswiftcrm.com';
const OUT = process.argv[2] || '/opt/swift/docs/ui-audit-2026-12-05-shots/coreswift';
const SHOTS = path.join(OUT, 'shots');
fs.mkdirSync(SHOTS, { recursive: true });

const TOKEN = fs.readFileSync(process.env.TOKEN_FILE || '/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };

const TABS = (process.env.TABS || [
  'dashboard', 'contacts', 'client-portal', 'duplicates', 'industries',
  'pipelines', 'companies', 'campaigns', 'broadcast', 'lists', 'analytics',
  'rules', 'tags', 'lead-scoring', 'email-templates', 'messages', 'notifications',
  'telnyx', 'deals', 'growth', 'tasks', 'tickets', 'agent', 'knowledge', 'training',
  'inbox', 'email-settings', 'ai-assistant', 'tracked-links', 'products',
  'custom-objects', 'checklists', 'round-robin', 'mcp',
  'profile', 'billing', 'integrations', 'data-mapping', 'booking', 'bookings',
  'team', 'webhooks', 'branding', 'mail-compliance',
  'portfolio', 'users', 'operator-actions', 'provisioning', 'widgets', 'native-apps',
  'audit-log', 'monitoring', 'telnyx-admin', 'email-admin', 'features-plans', 'configuration',
].join(',')).split(',').map(s => s.trim()).filter(Boolean);

const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--window-size=1500,1000'],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1500, height: 1000 });
  await page.emulateTimezone('America/New_York');

  let bucket = { errors: [], failures: [] };
  page.on('console', m => { if (m.type() === 'error') bucket.errors.push(m.text().slice(0, 300)); });
  page.on('pageerror', e => bucket.errors.push('uncaught: ' + String(e.message).slice(0, 300)));
  page.on('response', r => {
    const u = r.url();
    if (r.status() >= 400 && u.includes('/api/') && r.status() !== 401 && r.status() !== 402 && r.status() !== 403) {
      bucket.failures.push(r.status() + ' ' + u.replace(HOST, '').slice(0, 120));
    }
  });

  await page.goto(HOST + '/login', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await page.evaluate((t, u) => {
    localStorage.setItem('crm_token', t);
    localStorage.setItem('crm_user', JSON.stringify(u));
    localStorage.setItem('crm_banner_dismissed', '1');
    localStorage.setItem('crm_setup_hidden', '1');
  }, TOKEN, USER);

  const out = path.join(OUT, 'walk.jsonl');
  fs.writeFileSync(out, '');
  const rows = [];

  for (const tab of TABS) {
    bucket = { errors: [], failures: [] };
    const rec = { tab, at: new Date().toISOString() };
    try {
      await page.goto(`${HOST}/?tab=${encodeURIComponent(tab)}`, { waitUntil: 'domcontentloaded', timeout: 30000 });
      // wait for app to reach a settled state: appWrap visible and no spinner
      await page.waitForFunction(() => {
        const aw = document.getElementById('appWrap');
        return aw && getComputedStyle(aw).display !== 'none';
      }, { timeout: 12000 }).catch(() => {});
      await sleep(1400);
      // allow a second wave of async loads (cards that fetch after first paint)
      await sleep(900);
      const facts = await page.evaluate(() => {
        const vis = el => !!(el && el.offsetParent !== null);
        const tab = document.getElementById('mainContent') || document.body;
        const txt = (tab.innerText || '').trim();
        const buttons = [...tab.querySelectorAll('button')].filter(vis);
        const links = [...tab.querySelectorAll('a[href]')].filter(vis);
        const inputs = [...tab.querySelectorAll('input,select,textarea')].filter(vis);
        const tables = [...tab.querySelectorAll('table')].filter(vis);
        const rows = [...tab.querySelectorAll('tbody tr')].filter(vis);
        const spin = [...tab.querySelectorAll('.loading-wrap,.spinner')].filter(vis);
        const empty = [...tab.querySelectorAll('.empty-state,.placeholder-panel')].filter(vis);
        const toasts = [...document.querySelectorAll('.toast,.notification,.alert-danger,.error-box')].filter(vis);
        return {
          pageTitle: (document.getElementById('pageTitle') || {}).textContent || '',
          appVisible: getComputedStyle(document.getElementById('appWrap')).display !== 'none',
          textLen: txt.length,
          heading: txt.split('\n').filter(Boolean).slice(0, 3).join(' | ').slice(0, 160),
          buttons: buttons.length, links: links.length, inputs: inputs.length,
          tables: tables.length, tableRows: rows.length,
          spinners: spin.length,
          empties: empty.map(e => (e.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 120)),
          toasts: toasts.map(e => (e.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 160)),
          unlabeled: [...inputs].filter(i => i.type !== 'hidden' && !(i.getAttribute('aria-label') || i.getAttribute('aria-labelledby') || i.closest('label') || (i.id && document.querySelector('label[for="' + i.id + '"]')))).length,
          disabled: buttons.filter(b => b.disabled).map(b => (b.innerText || b.getAttribute('aria-label') || '').trim().slice(0, 40)),
          blankish: txt.length < 120,
          btnLabels: buttons.map(b => (b.innerText || b.getAttribute('aria-label') || b.title || '').replace(/\s+/g, ' ').trim().slice(0, 48)).filter(Boolean),
          inputLabels: [...inputs].filter(i => i.type !== 'hidden').map(i => (i.getAttribute('aria-label') || i.placeholder || i.name || i.id || i.type)).slice(0, 30),
        };
      }).catch(e => ({ evalError: String(e).slice(0, 200) }));
      Object.assign(rec, facts);
      const shot = path.join(SHOTS, tab + '.png');
      await page.screenshot({ path: shot, fullPage: false }).catch(() => {});
      rec.shot = shot;
    } catch (e) {
      rec.walkError = String(e).slice(0, 300);
    }
    rec.consoleErrors = bucket.errors.slice(0, 6);
    rec.apiFailures = bucket.failures.slice(0, 6);
    rows.push(rec);
    fs.appendFileSync(out, JSON.stringify(rec) + '\n');
    console.log(`[${tab}] len=${rec.textLen} btns=${rec.buttons} inp=${rec.inputs} err=${(rec.consoleErrors||[]).length} api=${(rec.apiFailures||[]).length}${rec.blankish ? ' BLANK' : ''}`);
  }

  // verdict rollup
  const bad = rows.filter(r => !r.appVisible || r.blankish || (r.consoleErrors || []).length || (r.apiFailures || []).length || (r.spinners || 0) > 0 || (r.walkError));
  fs.writeFileSync(path.join(OUT, 'walk-summary.json'), JSON.stringify({ total: rows.length, flagged: bad.map(r => r.tab), rows }, null, 1));
  console.log(`\n== ${rows.length} screens walked, ${bad.length} flagged ==`);
  console.log(bad.map(r => r.tab).join(', '));
  await browser.close();
})().catch(e => { console.error('FATAL', e); process.exit(1); });
