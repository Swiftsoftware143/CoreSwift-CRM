#!/usr/bin/env node
/**
 * ui-audit-clicks3.cjs — kanban t_f621aa30. Second pass over the screens the first pass did not
 * reach. It clicks ONLY controls that open or read something; every state-changing control
 * (activate/pause/delete/invite/send/sync/…) is recorded as skipped and never touched. The first
 * pass taught this the hard way: a "Refresh"-shaped sweep also pressed Pause on a live campaign
 * (restored the same hour, no enrollments existed).
 */
'use strict';
const fs = require('fs');
const path = require('path');
const puppeteer = require('puppeteer');

const HOST = 'https://app.coreswiftcrm.com';
const OUT = process.argv[2] || '/opt/swift/docs/ui-audit-2026-12-05-shots/coreswift';
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const TABS = (process.argv[3] || '').split(',').filter(Boolean);
const SKIP = /activate|deactivate|pause|resume|mark|run |start|stop|delete|remove|archive|disconnect|cancel|erase|purge|revoke|rotate|reset|charge|checkout|pay\b|upgrade|subscribe|unsubscribe|send|publish|push|sync|test|simulate|import|wipe|terminate|demote|disable|approve|reject|logout|sign out|invite|copy|new api key|generate|create key|rotate/i;
const OPEN = /^(view|open|details?|edit|compose|new\b|\+\s|✏|📅|🖊|🔄|↻|refresh|reload|show|report|settings?|help|guide|configure|manage|history|log|preview|search|filter|what|how|📖|ℹ|🔍|⚙|🧾|👁|📋\s*view)/i;
const sleep = ms => new Promise(r => setTimeout(r, ms));

const ENUM = () => {
  const mc = document.getElementById('mainContent');
  if (!mc) return [];
  const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
  const els = [...mc.querySelectorAll('button, a[href], [role="button"], summary')].filter(vis);
  return els.map(e => ({
    label: (e.innerText || e.value || e.getAttribute('aria-label') || e.title || '').replace(/\s+/g, ' ').trim().slice(0, 60),
    tag: e.tagName.toLowerCase(),
    href: e.getAttribute('href') || '',
  })).filter(c => c.label);
};

(async () => {
  const browser = await puppeteer.launch({ headless: 'new', executablePath: '/usr/bin/chromium', args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'] });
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
  await page.goto(HOST + '/?tab=dashboard', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await page.waitForFunction(() => { const a = document.getElementById('appWrap'); return a && getComputedStyle(a).display !== 'none'; }, { timeout: 15000 }).catch(() => {});
  await sleep(2500);

  const file = path.join(OUT, 'clicks2.jsonl');
  fs.writeFileSync(file, '');

  for (const tab of TABS) {
    await page.evaluate(t => { if (typeof switchTab === 'function') switchTab(t); }, tab).catch(() => {});
    await sleep(2200);
    const controls = await page.evaluate(ENUM);
    const seen = new Set();
    let picked = 0;
    for (const c of controls) {
      if (picked >= 6) break;
      const key = c.label.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      if (SKIP.test(c.label) || !OPEN.test(c.label)) { fs.appendFileSync(file, JSON.stringify({ tab, control: c.label, outcome: 'skipped-state-or-write' }) + '\n'); continue; }
      picked++;
      await page.evaluate(t => { if (typeof switchTab === 'function') switchTab(t); }, tab).catch(() => {});
      await sleep(1400);
      errors = []; writes = [];
      const before = await page.evaluate(() => ({
        text: ((document.getElementById('mainContent') || {}).innerText || '').length,
        overlays: document.querySelectorAll('#csDocOverlay, [role="dialog"], .modal').length,
        modal: ((document.getElementById('modalContainer') || {}).innerHTML || '').length,
      }));
      const rec = { tab, control: c.label, tag: c.tag, pass: 2 };
      try {
        const clicked = await page.evaluate((label, tag) => {
          const mc = document.getElementById('mainContent');
          const vis = el => !!(el && el.offsetParent !== null && el.getBoundingClientRect().width > 4);
          const els = [...mc.querySelectorAll('button, a[href], [role="button"], summary')].filter(vis);
          const norm = s => (s || '').replace(/\s+/g, ' ').trim();
          const hit = els.find(e => norm(e.innerText || e.value || e.getAttribute('aria-label') || e.title) === label && e.tagName.toLowerCase() === tag);
          if (!hit) return false;
          hit.scrollIntoView({ block: 'center' });
          hit.click();
          return true;
        }, c.label, c.tag);
        rec.clicked = clicked;
        await sleep(1400);
        const after = await page.evaluate(() => ({
          text: ((document.getElementById('mainContent') || {}).innerText || '').length,
          overlays: document.querySelectorAll('#csDocOverlay, [role="dialog"], .modal').length,
          modal: ((document.getElementById('modalContainer') || {}).innerHTML || '').length,
          toast: [...document.querySelectorAll('.toast,[class*=toast]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).join(' / ').slice(0, 120),
          errorsVisible: [...document.querySelectorAll('.error,[class*=error]')].filter(e => e.offsetParent).map(e => (e.innerText || '').replace(/\s+/g, ' ').trim()).slice(0, 2).join(' | ').slice(0, 120),
        }));
        rec.modalOpened = after.modal > before.modal || after.overlays > before.overlays;
        rec.toast = after.toast;
        rec.textDelta = after.text - before.text;
        rec.writes = writes.slice(0, 3);
        rec.errorsVisible = after.errorsVisible;
        rec.consoleErrors = errors.slice(0, 2);
        rec.outcome = !clicked ? 'not-found' : ((rec.modalOpened || rec.toast || Math.abs(rec.textDelta) > 20 || writes.length || after.errorsVisible) ? 'did-something' : 'NOTHING');
        await page.keyboard.press('Escape').catch(() => {});
      } catch (e) { rec.outcome = 'error'; rec.error = String(e).slice(0, 200); }
      fs.appendFileSync(file, JSON.stringify(rec) + '\n');
      console.log(`${tab} | ${c.label} -> ${rec.outcome}${rec.modalOpened ? ' [modal]' : ''}${rec.writes && rec.writes.length ? ' [' + rec.writes[0] + ']' : ''}`);
    }
  }
  await browser.close();
  console.log('DONE');
})().catch(e => { console.error('FATAL', e); process.exit(1); });
