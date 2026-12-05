#!/usr/bin/env node
/* revenue-card-proof.cjs — real-browser proof of the CoreSwift admin dashboard's recurring-revenue
 * card (2026-12-05).
 *
 * Legs, all against admin.coreswiftcrm.com (the served console, not the repo):
 *   A the card renders under the stats tiles
 *   B its MRR text equals the API's own figure for this session (formatted), so the card cannot be a
 *     static $0
 *   C the sub-line names the operator's own/portfolio workspaces as EXCLUDED when there are any
 *   D no uncaught page error
 *   E screenshot written for the visual record
 *
 * usage: node scripts/revenue-card-proof.cjs <api-mrr-cents> [out.png]
 */
'use strict';
const fs = require('fs');
const puppeteer = require('/usr/lib/node_modules/puppeteer');

const HOST = 'https://admin.coreswiftcrm.com/';
const API_MRR = Number(process.argv[2]);
const OUT = process.argv[3] || '/tmp/revenue-card.png';
const PW = fs.readFileSync('/root/.swift_admin_pw', 'utf8').trim();
const fails = [];
function check(name, ok, detail) {
  console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' — ' + detail : ''));
  if (!ok) fails.push(name);
}

(async () => {
  const browser = await puppeteer.launch({
    headless: true,
    userDataDir: '/tmp/pptr-' + Date.now(),
    executablePath: '/usr/bin/chromium-browser',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1440, height: 1000 });
  const errs = [];
  page.on('pageerror', e => errs.push(String(e.message || e).slice(0, 200)));
  await page.goto(HOST, { waitUntil: 'networkidle2', timeout: 60000 });
  await page.type('#loginEmail', 'swiftsoftware143@yahoo.com');
  await page.type('#loginPassword', PW);
  await page.keyboard.press('Enter');
  await page.waitForFunction(
    () => document.querySelector('#loginScreen') &&
          getComputedStyle(document.querySelector('#loginScreen')).display === 'none',
    { timeout: 30000 });

  // dashboard is the landing tab; the card chains onto its loader
  let card = null;
  for (let i = 0; i < 40; i++) {
    card = await page.evaluate(() => {
      const el = document.querySelector('[data-console="recurring-revenue"]');
      if (!el) return null;
      const mrr = el.querySelector('[data-revenue="mrr"]');
      return { text: (el.innerText || '').replace(/\s+/g, ' ').trim(), mrr: mrr ? mrr.innerText.trim() : '' };
    });
    if (card) break;
    await new Promise(r => setTimeout(r, 500));
  }
  check('A: the recurring-revenue card renders on the dashboard', !!card);
  if (card) {
    const want = '$' + Math.round(API_MRR / 100).toLocaleString('en-US');
    check('B: the card shows the API figure', card.mrr.indexOf(want) === 0,
      'card="' + card.mrr + '" api="' + want + '"');
    check('C: the card text carries the exclusion sentence', /excluded|kept out/i.test(card.text),
      card.text.slice(0, 220));
    console.log('CARD TEXT: ' + card.text.slice(0, 400));
  }
  check('D: no uncaught page error', errs.length === 0, errs.join(' | '));
  await page.screenshot({ path: OUT, fullPage: false });
  check('E: screenshot written', fs.existsSync(OUT), OUT);
  await browser.close();
  console.log('SCRIPT RC=' + (fails.length ? 1 : 0));
  process.exit(fails.length ? 1 : 0);
})().catch(e => { console.error('FATAL', e.message); process.exit(1); });
