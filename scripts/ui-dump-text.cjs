'use strict';
const fs = require('fs');
const puppeteer = require('puppeteer');
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const TABS = (process.argv[2] || 'messages,notifications,users,provisioning,portfolio,monitoring,configuration,tasks').split(',');
const sleep = ms => new Promise(r => setTimeout(r, ms));
(async () => {
  const b = await puppeteer.launch({ headless: 'new', executablePath: '/usr/bin/chromium', args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  const p = await b.newPage();
  await p.setViewport({ width: 1500, height: 1000 });
  await p.goto('https://app.coreswiftcrm.com/login', { waitUntil: 'domcontentloaded' });
  await p.evaluate((t, u) => { localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u)); localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1'); }, TOKEN, USER);
  for (const tab of TABS) {
    await p.goto('https://app.coreswiftcrm.com/?tab=' + tab, { waitUntil: 'domcontentloaded' });
    await sleep(3200);
    const t = await p.evaluate(() => (document.getElementById('mainContent') || {}).innerText || '');
    console.log('\n===== ' + tab + ' =====\n' + t.replace(/\n{2,}/g, '\n').slice(0, 1200));
  }
  await b.close();
})();
