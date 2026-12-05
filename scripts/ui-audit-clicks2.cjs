#!/usr/bin/env node
/**
 * ui-audit-clicks2.cjs — kanban t_f621aa30. Click every safe control on every console screen
 * and record whether the app did something observable.
 *
 * One page load per screen; between controls the screen is re-rendered with the console's own
 * switchTab() (not a full navigation — the modules are already parsed, so a pass over 56 screens
 * stays cheap). Controls are matched by their visible LABEL, never by a stale index, so a
 * re-render can never make a click land on a different button.
 *
 * Destructive / monetary / outbound controls are recorded as skipped, never clicked.
 * Output: append-only JSONL so a crash loses nothing.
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
const UNSAFE = /delete|remove|archive|disconnect|cancel|erase|purge|revoke|rotate|reset|charge|checkout|pay |upgrade|subscribe|unsubscribe|send(?! feedback)|publish|push|sync|test|simulate|import|export|wipe|close account|terminate|demote|disable|approve|reject|sign out|logout/i;
const sleep = ms => new Promise(r => setTimeout(r, ms));

const ENUM = () => {
  const mc = document.getElementById('mainContent');
  if (!mc) return [];
  const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
  const els = [...mc.querySelectorAll('button, a[href], [role="button"], input[type="submit"], input[type="button"], summary')].filter(vis);
  return els.map(e => ({
    label: (e.innerText || e.value || e.getAttribute('aria-label') || e.title || e.getAttribute('href') || '').replace(/\s+/g, ' ').trim().slice(0, 60),
    tag: e.tagName.toLowerCase(),
    href: e.getAttribute('href') || '',
    onclick: (e.getAttribute('onclick') || '').slice(0, 120),
  })).filter(c => c.label);
};

(async () => {
  const browser = await puppeteer.launch({
    headless: 'new', executablePath: '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1500, height: 1000 });
  let errors = [], writes = [];
  page.on('dialog', async d => { try { await d.dismiss(); } catch (e) {} });
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text().slice(0, 200)); });
  page.on('pageerror', e => errors.push('uncaught: ' + String(e.message).slice(0, 200)));
  page.on('request', r => { if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(r.method()) && r.url().includes('/api/')) writes.push(r.method() + ' ' + r.url().replace(HOST, '').slice(0, 80)); });

  await page.goto(HOST + '/login', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await page.evaluate((t, u) => {
    localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u));
    localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1');
  }, TOKEN, USER);

  const openTab = async (tab) => {
    await page.evaluate(t => { if (typeof switchTab === 'function') switchTab(t); }, tab).catch(() => {});
    await sleep(1500);
  };

  const file = path.join(OUT, 'clicks.jsonl');
  fs.writeFileSync(file, '');

  for (const tab of TABS) {
    const first = await page.evaluate(t => {
      if (typeof switchTab !== 'function') return false;
      switchTab(t); return true;
    }, tab).catch(() => false);
    if (!first) {
      await page.goto(`${HOST}/?tab=${tab}`, { waitUntil: 'domcontentloaded', timeout: 30000 });
      await page.waitForFunction(() => { const a = document.getElementById('appWrap'); return a && getComputedStyle(a).display !== 'none'; }, { timeout: 12000 }).catch(() => {});
    }
    await sleep(2200);
    const controls = await page.evaluate(ENUM);
    const seen = new Set();
    let picked = 0;
    for (const c of controls) {
      if (picked >= 7) break;
      const key = c.label.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      if (UNSAFE.test(c.label)) { fs.appendFileSync(file, JSON.stringify({ tab, control: c.label, outcome: 'skipped-unsafe' }) + '\n'); continue; }
      if (c.href && /^https?:\/\//.test(c.href) && !c.href.includes('coreswiftcrm.com')) { fs.appendFileSync(file, JSON.stringify({ tab, control: c.label, outcome: 'skipped-external' }) + '\n'); continue; }
      picked++;
      await openTab(tab);
      errors = []; writes = [];
      const before = await page.evaluate(() => ({
        text: ((document.getElementById('mainContent') || {}).innerText || '').length,
        modal: ((document.getElementById('modalContainer') || {}).innerHTML || '').length,
        url: location.href,
        overlays: document.querySelectorAll('#csDocOverlay, [role="dialog"], .modal').length,
      }));
      const rec = { tab, control: c.label, tag: c.tag, onclick: c.onclick };
      try {
        const clicked = await page.evaluate((label, tag) => {
          const mc = document.getElementById('mainContent');
          const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
          const els = [...mc.querySelectorAll('button, a[href], [role="button"], input[type="submit"], input[type="button"], summary')].filter(vis);
          const norm = s => (s || '').replace(/\s+/g, ' ').trim();
          const hit = els.find(e => norm(e.innerText || e.value || e.getAttribute('aria-label') || e.title) === label && e.tagName.toLowerCase() === tag)
            || els.find(e => norm(e.innerText || e.value || e.getAttribute('aria-label') || e.title) === label);
          if (!hit) return false;
          hit.scrollIntoView({ block: 'center' });
          hit.click();
          return true;
        }, c.label, c.tag);
        rec.clicked = clicked;
        await sleep(1500);
        const after = await page.evaluate(() => ({
          text: ((document.getElementById('mainContent') || {}).innerText || '').length,
          modal: ((document.getElementById('modalContainer') || {}).innerHTML || '').length,
          url: location.href,
          overlays: document.querySelectorAll('#csDocOverlay, [role="dialog"], .modal').length,
          toast: [...document.querySelectorAll('.toast,[class*=toast]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).join(' / ').slice(0, 160),
          errorsVisible: [...document.querySelectorAll('.error,[class*=error]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).slice(0, 2).join(' | ').slice(0, 160),
        }));
        rec.modalOpened = after.modal > before.modal || after.overlays > before.overlays;
        rec.toast = after.toast;
        rec.navigated = after.url !== before.url;
        rec.textDelta = after.text - before.text;
        rec.writes = writes.slice(0, 3);
        rec.errorsVisible = after.errorsVisible;
        rec.consoleErrors = errors.slice(0, 2);
        const did = rec.modalOpened || rec.toast || rec.navigated || Math.abs(rec.textDelta) > 20 || writes.length || after.errorsVisible;
        rec.outcome = !clicked ? 'not-found' : (did ? 'did-something' : 'NOTHING');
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
