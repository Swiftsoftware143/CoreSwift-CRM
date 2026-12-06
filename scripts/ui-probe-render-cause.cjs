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
  await p.evaluateOnNewDocument(() => {
    window.__renders = [];
    const iv = setInterval(() => {
      if (typeof window.renderTab === 'function' && !window.__wrapped) {
        window.__wrapped = true;
        const orig = window.renderTab;
        window.renderTab = function (id) {
          window.__renders.push({ id, stack: new Error().stack.split('\n').slice(1, 6).join(' < ') });
          return orig.apply(this, arguments);
        };
        clearInterval(iv);
      }
    }, 5);
  });
  await p.goto('https://app.coreswiftcrm.com/login', { waitUntil: 'domcontentloaded' });
  await p.evaluate((t, u) => { localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u)); localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1'); }, TOKEN, USER);
  await p.goto('https://app.coreswiftcrm.com/?tab=tasks', { waitUntil: 'domcontentloaded' });
  await sleep(4500);
  const r = await p.evaluate(() => ({ renders: window.__renders.filter(x => x.id === 'tasks'), total: window.__renders.length, bar: (document.getElementById('leadTaskBar') || {}).innerText }));
  console.log(JSON.stringify(r, null, 1).slice(0, 2500));
  await b.close();
})();
