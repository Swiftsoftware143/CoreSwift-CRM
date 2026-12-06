'use strict';
const fs = require('fs');
const puppeteer = require('puppeteer');
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const sleep = ms => new Promise(r => setTimeout(r, ms));
(async () => {
  const b = await puppeteer.launch({ headless: 'new', executablePath: '/usr/bin/chromium', args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  const p = await b.newPage();
  await p.setViewport({ width: 1500, height: 1000 });
  const errs = [], apis = [];
  p.on('console', m => { if (m.type() === 'error') errs.push(m.text().slice(0, 200)); });
  p.on('pageerror', e => errs.push('uncaught ' + e.message.slice(0, 200)));
  p.on('response', r => { if (r.url().includes('/api/')) apis.push(r.status() + ' ' + r.url().replace('https://app.coreswiftcrm.com', '').slice(0, 90)); });
  await p.goto('https://app.coreswiftcrm.com/login', { waitUntil: 'domcontentloaded' });
  await p.evaluate((t, u) => { localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u)); localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1'); }, TOKEN, USER);
  await p.goto('https://app.coreswiftcrm.com/?tab=tasks', { waitUntil: 'domcontentloaded' });
  await sleep(4000);
  const out = await p.evaluate(() => {
    const all = [...document.querySelectorAll('#leadTaskBar')];
    return {
      count: all.length,
      each: all.map(e => ({ visible: e.offsetParent !== null, text: (e.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 90) })),
      panels: [...document.querySelectorAll('#tabPanels > *')].map(e => ({ id: e.id, disp: getComputedStyle(e).display, txt: (e.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 40) })),
    };
  });
  const api = await p.evaluate(async () => {
    try { const r = await fetch('/api/scoring/lead-tasks', { headers: { Authorization: 'Bearer ' + localStorage.getItem('crm_token') } }); return { status: r.status, body: (await r.text()).slice(0, 200) }; }
    catch (e) { return { err: String(e) }; }
  });
  console.log(JSON.stringify(out, null, 1));
  console.log('DIRECT API', JSON.stringify(api));
  console.log('ERR', errs.slice(0, 5));
  console.log('APIS', apis.filter(a => /scoring|tasks/.test(a)));
  await b.close();
})();
