// Live proof: a support notification's #ticket=<id> link opens THAT ticket in the console.
// Read-only: signs in as the operator IN THE CONSOLE (the console keeps its session in memory, so a
// fragment is honoured after sign-in), then prints what the console rendered.
const puppeteer = require('/opt/swift/browser-run/node_modules/puppeteer-core');
const UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';
const fs = require('fs');
const TICKET = process.argv[2];
const EXPECT = process.argv[3] || '';

(async () => {
  const pw = fs.readFileSync('/root/.swift_admin_pw', 'utf8').trim();
  const browser = await puppeteer.launch({
    executablePath: '/root/.cache/puppeteer/chrome/linux-127.0.6533.88/chrome-linux64/chrome',
    args: ['--no-sandbox', '--disable-dev-shm-usage'],
  });
  const page = await browser.newPage();
  await page.setUserAgent(UA);
  await page.setViewport({ width: 1440, height: 900 });
  await page.goto('https://admin.coreswiftcrm.com/#ticket=' + TICKET, { waitUntil: 'networkidle2' });
  await page.waitForSelector('#loginEmail', { timeout: 20000 });
  await page.type('#loginEmail', 'swiftsoftware143@yahoo.com');
  await page.type('#loginPassword', pw);
  await page.click('button.btn-primary');
  await new Promise(r => setTimeout(r, 9000));
  const info = await page.evaluate(() => ({
    hash: location.hash,
    screen: (document.getElementById('pageTitle') || {}).textContent || '',
    text: document.body.innerText.replace(/\n+/g, ' | ').slice(0, 1500),
    modal: !!document.querySelector('#modalContainer .modal-body'),
    modalText: (document.querySelector('#modalContainer .modal-body') || {}).innerText || '',
  }));
  fs.writeFileSync('/root/.hermes/cache/scratch/cs-deeplink.png', await page.screenshot());
  console.log('HASH', info.hash, '| SCREEN', info.screen, '| MODAL', info.modal);
  console.log('MODALTEXT>>>', info.modalText.replace(/\n+/g, ' | ').slice(0, 400));
  console.log('BODY>>>', info.text.slice(0, 400));
  if (EXPECT) console.log(info.text.includes(EXPECT) || info.modalText.includes(EXPECT)
    ? 'PASS: the console opened the ticket from the fragment'
    : 'FAIL: expected ticket text not rendered');
  await browser.close();
})().catch(e => { console.log('ERR', e.message); process.exit(1); });
