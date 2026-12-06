'use strict';
const fs = require('fs');
const puppeteer = require('puppeteer');
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const tab = process.argv[2] || 'contacts';
(async () => {
  const b = await puppeteer.launch({ headless: 'new', executablePath: '/usr/bin/chromium', args: ['--no-sandbox', '--disable-dev-shm-usage'] });
  const p = await b.newPage();
  await p.setViewport({ width: 1500, height: 1000 });
  await p.goto('https://app.coreswiftcrm.com/login', { waitUntil: 'domcontentloaded' });
  await p.evaluate((t, u) => { localStorage.setItem('crm_token', t); localStorage.setItem('crm_user', JSON.stringify(u)); localStorage.setItem('crm_banner_dismissed', '1'); localStorage.setItem('crm_setup_hidden', '1'); }, TOKEN, USER);
  await p.goto('https://app.coreswiftcrm.com/?tab=' + tab, { waitUntil: 'domcontentloaded' });
  await new Promise(r => setTimeout(r, 4000));
  const out = await p.evaluate(() => {
    function shape(el, depth) {
      if (!el || depth > 4) return '';
      const id = el.id ? '#' + el.id : '';
      const cls = el.className && typeof el.className === 'string' ? '.' + el.className.split(/\s+/).slice(0, 3).join('.') : '';
      const n = el.children.length;
      const t = (el.innerText || '').trim().length;
      let s = '  '.repeat(depth) + el.tagName.toLowerCase() + id + cls + ` [kids=${n} txt=${t}]\n`;
      for (const c of [...el.children].slice(0, 8)) s += shape(c, depth + 1);
      return s;
    }
    const mc = document.getElementById('mainContent');
    const clicks = [...document.querySelectorAll('[onclick]')].filter(e => e.offsetParent).map(e => (e.innerText || e.getAttribute('aria-label') || e.title || '').replace(/\s+/g, ' ').trim().slice(0, 40)).filter(Boolean);
    return { tree: shape(mc, 0), buttons: document.querySelectorAll('button').length, clickables: clicks.length, labels: clicks.slice(0, 60) };
  });
  console.log(out.tree);
  console.log('BUTTONS', out.buttons, 'CLICKABLES', out.clickables);
  console.log(JSON.stringify(out.labels));
  await b.close();
})();
