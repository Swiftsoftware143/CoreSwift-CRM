#!/usr/bin/env node
/**
 * ui-audit-clicks.cjs — kanban t_f621aa30. Click every safe control on every console screen
 * and record whether the app did something observable.
 *
 * For each screen: enumerate visible controls inside #mainContent (buttons, links with handlers,
 * role=button), skip anything destructive/monetary/outbound, then for each control:
 *   reload the screen -> click -> watch 1.8s for a modal, a toast, a navigation, a network write,
 *   or a visible content change -> record the outcome.
 *
 * Output: append-only JSONL so a crash loses nothing.
 * Usage: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/ui-audit-clicks.cjs [outdir] [tabs]
 */
'use strict';
const fs = require('fs');
const path = require('path');
const puppeteer = require('puppeteer');

const HOST = 'https://app.coreswiftcrm.com';
const OUT = process.argv[2] || '/opt/swift/docs/ui-audit-2026-12-05-shots/coreswift';
fs.mkdirSync(OUT, { recursive: true });
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const ONLY = (process.argv[3] || '').split(',').filter(Boolean);
const TABS = ONLY.length ? ONLY : [
  'dashboard', 'contacts', 'client-portal', 'duplicates', 'industries', 'pipelines', 'companies',
  'campaigns', 'broadcast', 'lists', 'analytics', 'rules', 'tags', 'lead-scoring', 'email-templates',
  'messages', 'notifications', 'telnyx', 'deals', 'growth', 'tasks', 'tickets', 'agent', 'knowledge',
  'training', 'inbox', 'email-settings', 'ai-assistant', 'tracked-links', 'products', 'custom-objects',
  'checklists', 'round-robin', 'mcp', 'profile', 'billing', 'integrations', 'data-mapping', 'booking',
  'bookings', 'team', 'webhooks', 'branding', 'mail-compliance', 'portfolio', 'users',
  'operator-actions', 'provisioning', 'widgets', 'native-apps', 'audit-log', 'monitoring',
  'telnyx-admin', 'email-admin', 'features-plans', 'configuration',
];
// never click anything that spends money, writes outward, or destroys data
const UNSAFE = /delete|remove|archive|disconnect|cancel|erase|purge|revoke|rotate|reset|charge|checkout|pay |upgrade|subscribe|unsubscribe|send(?! feedback)|publish|push|sync|test|simulate|import|export|wipe|close account|terminate|demote|disable|approve|reject|sign out|logout|cancel subscription/i;
const sleep = ms => new Promise(r => setTimeout(r, ms));

(async () => {
  const browser = await puppeteer.launch({
    headless: 'new', executablePath: '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1500, height: 1000 });
  let errors = [], writes = [];
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text().slice(0, 200)); });
  page.on('pageerror', e => errors.push('uncaught: ' + String(e.message).slice(0, 200)));
  page.on('dialog', async d => { try { await d.dismiss(); } catch (e) {} });
  page.on('request', r => { if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(r.method()) && r.url().includes('/api/')) writes.push(r.method() + ' ' + r.url().replace(HOST, '').slice(0, 80)); });

  await page.goto(HOST + '/login', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await page.evaluate((t, u) => {
    localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u));
    localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1');
  }, TOKEN, USER);

  const file = path.join(OUT, 'clicks.jsonl');
  const load = async (tab) => {
    await page.goto(`${HOST}/?tab=${tab}`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForFunction(() => { const a = document.getElementById('appWrap'); return a && getComputedStyle(a).display !== 'none'; }, { timeout: 12000 }).catch(() => {});
    await sleep(1200);
  };

  for (const tab of TABS) {
    await load(tab);
    const controls = await page.evaluate(() => {
      const mc = document.getElementById('mainContent');
      if (!mc) return [];
      const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
      const els = [...mc.querySelectorAll('button, a[href], [role="button"], input[type="submit"], input[type="button"], summary')].filter(vis);
      return els.map((e, i) => {
        const label = (e.innerText || e.value || e.getAttribute('aria-label') || e.title || e.getAttribute('href') || '').replace(/\s+/g, ' ').trim().slice(0, 60);
        return { i, label, tag: e.tagName.toLowerCase(), href: e.getAttribute('href') || '' };
      }).filter(c => c.label);
    });
    const seen = new Set();
    let picked = 0;
    for (const c of controls) {
      if (picked >= 6) break;
      const key = c.label.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      if (UNSAFE.test(c.label)) { fs.appendFileSync(file, JSON.stringify({ tab, control: c.label, outcome: 'skipped-unsafe' }) + '\n'); continue; }
      if (c.href && /^(https?:)?\/\//.test(c.href) && !c.href.includes('coreswiftcrm.com')) { fs.appendFileSync(file, JSON.stringify({ tab, control: c.label, outcome: 'skipped-external' }) + '\n'); continue; }
      picked++;
      await load(tab);
      errors = []; writes = [];
      const before = await page.evaluate(() => ({
        text: (document.getElementById('mainContent') || {}).innerText || '',
        modal: (document.getElementById('modalContainer') || {}).innerHTML || '',
        url: location.href,
      }));
      const rec = { tab, control: c.label, tag: c.tag };
      try {
        const clicked = await page.evaluate((idx) => {
          const mc = document.getElementById('mainContent');
          const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
          const els = [...mc.querySelectorAll('button, a[href], [role="button"], input[type="submit"], input[type="button"], summary')].filter(vis);
          if (!els[idx]) return false;
          els[idx].scrollIntoView({ block: 'center' });
          els[idx].click();
          return true;
        }, (() => { const mcLen = controls.findIndex(x => x.label === c.label); return mcLen; })());
        rec.clicked = clicked;
        await sleep(1500);
        const after = await page.evaluate(() => ({
          text: (document.getElementById('mainContent') || {}).innerText || '',
          modal: (document.getElementById('modalContainer') || {}).innerHTML || '',
          url: location.href,
          toast: [...document.querySelectorAll('.toast,[class*=toast],[class*=notification]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).join(' / ').slice(0, 160),
          dialog: !!document.querySelector('[role="dialog"]:not([style*="display: none"]), .modal, #modalContainer *'),
          errorsVisible: [...document.querySelectorAll('.error,[class*=error]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).slice(0, 2).join(' | ').slice(0, 160),
        }));
        rec.modalOpened = !!(after.modal && after.modal !== before.modal);
        rec.toast = after.toast;
        rec.navigated = after.url !== before.url;
        rec.textDelta = after.text.length - before.text.length;
        rec.writes = writes.slice(0, 3);
        rec.errorsVisible = after.errorsVisible;
        rec.consoleErrors = errors.slice(0, 2);
        const did = rec.modalOpened || rec.toast || rec.navigated || Math.abs(rec.textDelta) > 20 || writes.length || after.errorsVisible;
        rec.outcome = did ? 'did-something' : 'NOTHING';
        // close any modal we opened so the next reload is clean
        await page.keyboard.press('Escape').catch(() => {});
      } catch (e) {
        rec.outcome = 'error';
        rec.error = String(e).slice(0, 200);
      }
      fs.appendFileSync(file, JSON.stringify(rec) + '\n');
      console.log(`${tab} | ${c.label} -> ${rec.outcome}${rec.modalOpened ? ' [modal]' : ''}${rec.toast ? ' [toast]' : ''}${rec.writes && rec.writes.length ? ' [' + rec.writes[0] + ']' : ''}`);
    }
  }
  await browser.close();
  console.log('DONE');
})().catch(e => { console.error('FATAL', e); process.exit(1); });
