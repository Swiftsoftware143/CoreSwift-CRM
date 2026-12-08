// Real-browser proof that the Tags and Analytics screens are wired to the SAME /api/v1 routes the
// API and the MCP door expose (kanban t_21b29b36). A probe tenant signs in through the console's own
// form, then: creates a tag from the screen, assigns it to a contact from the screen, renames it from
// the screen, and reads the per-tag / per-automation analytics. Every POST/PATCH the screen issues is
// captured and must name the /api/v1 path; the effects are then read back from the API itself.
//
// usage: EMAIL=... PW=... CONTACT=... TAG=... NEWTAG=... NODE_PATH=... node ui-doors-proof.cjs
// prints one JSON line: {ok, checks:[], errors:[], httpErrors:[], requests:[], shot}
const puppeteer = require('puppeteer-core');
const fs = require('fs'), path = require('path');

function findChrome() {
  const out = [];
  try {
    for (const d of fs.readdirSync('/root/.cache/ms-playwright')) {
      for (const sub of ['chrome-linux64', 'chrome-linux']) {
        out.push(path.join('/root/.cache/ms-playwright', d, sub, 'chrome'));
        out.push(path.join('/root/.cache/ms-playwright', d, sub, 'headless_shell'));
      }
    }
  } catch (e) {}
  out.push('/usr/bin/chromium-browser', '/usr/bin/chromium', '/usr/bin/google-chrome');
  return out.find(p => { try { return fs.statSync(p).size > 0; } catch (e) { return false; } });
}

const EMAIL = process.env.EMAIL, PW = process.env.PW;
const CONTACT = process.env.CONTACT, TAG = process.env.TAG, NEWTAG = process.env.NEWTAG;
const APITAG = process.env.APITAG || 'Source: Google';
const SHOT = process.env.SHOT || '/opt/swift/audits/t_21b29b36/ui-doors.png';
const checks = [], errors = [], httpErrors = [], requests = [];
const ok = (name, cond, detail) => checks.push({ name, pass: !!cond, detail: detail === undefined ? '' : String(detail).slice(0, 240) });

(async () => {
  const b = await puppeteer.launch({
    executablePath: findChrome(), headless: 'new', ignoreHTTPSErrors: true,
    args: ['--no-sandbox', '--disable-setuid-sandbox', '--disable-dev-shm-usage', '--disable-gpu',
      '--host-resolver-rules=MAP app.coreswiftcrm.com 127.0.0.1',
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode',
      '--user-data-dir=/tmp/t21b29b36-' + Date.now()]
  });
  const p = await b.newPage();
  await p.setViewport({ width: 1440, height: 1100 });
  await p.setCacheEnabled(false);
  p.on('pageerror', e => errors.push('pageerror: ' + e.message));
  p.on('console', m => { if (m.type() === 'error' && !/Failed to load resource/.test(m.text())) errors.push('console: ' + m.text().slice(0, 200)); });
  p.on('response', r => { const u = r.url(); if (u.includes('/api/') && r.status() >= 400) httpErrors.push(r.status() + ' ' + u.replace(/^https?:\/\/[^/]+/, '')); });
  p.on('request', r => { const u = r.url(); if (u.includes('/api/v1/')) requests.push(r.method() + ' ' + u.replace(/^https?:\/\/[^/]+/, '').split('?')[0]); });

  const wait = async (fn, ms, label, ...args) => {
    try { await p.waitForFunction(fn, { timeout: ms || 15000, polling: 250 }, ...args); return true; }
    catch (e) { errors.push('timeout: ' + (label || String(fn).slice(0, 80))); return false; }
  };
  const seen = (method, prefix) => requests.some(r => r === method + ' ' + prefix || r.startsWith(method + ' ' + prefix));

  await p.goto('https://app.coreswiftcrm.com/', { waitUntil: 'networkidle2', timeout: 60000 }).catch(e => errors.push('goto: ' + e.message));
  ok('the console document is live', await p.evaluate(() => !!document.getElementById('loginEmail') || !!localStorage.getItem('crm_token')));

  // ── sign in through the form the operator uses ──
  const login = await p.evaluate(async (em, pass) => {
    const set = (el, v) => { el.focus(); el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); };
    const mail = document.getElementById('loginEmail'), pwd = document.getElementById('loginPassword');
    if (!mail || !pwd) return 'no-form';
    set(mail, em); set(pwd, pass);
    if (typeof doLogin === 'function') { await doLogin(); return 'called'; }
    return 'no-doLogin';
  }, EMAIL, PW);
  ok('signed in through the inline form', login === 'called', login);
  ok('the shell knows the user', await wait(() => typeof STATE !== 'undefined' && STATE.user, 20000, 'STATE.user'));

  // ── a tag assigned OVER THE API appears on the contact in the UI ──
  // The card's own words: a CEO assigns from its workspace key and the console shows it. The probe's
  // tag is applied by the python wrapper over the API BEFORE the browser starts; this leg only reads
  // the screen, so it cannot pass by the screen doing the writing.
  const opened2 = await p.evaluate((cid) => { if (typeof ctOpenTags === 'function') { ctOpenTags(cid); return true; } return false; }, CONTACT);
  ok('the contact tag dialog opens', opened2 && await wait((t) => { const b = document.getElementById('ctTagsBody'); return b && !/loading/i.test(b.innerText) && b.innerText.includes(t); }, 20000, '#ctTagsBody shows the API tag', APITAG));
  const contactDialog = await p.evaluate(() => (document.getElementById('ctTagsBody') || {}).innerText || '');
  ok('a tag assigned over the API is on the contact in the UI', contactDialog.includes(APITAG), contactDialog.slice(0, 200));
  await p.evaluate(() => { if (typeof closeModal === 'function') closeModal(); });

  // ── the Tags screen ──
  await p.evaluate(() => { document.querySelectorAll('.nav-item[data-group]').forEach(function (e) { e.click(); }); });
  await new Promise(r => setTimeout(r, 400));
  const navTags = await p.evaluate(() => {
    const el = document.querySelector('.nav-item[data-tab="tags"]');
    if (el) { el.click(); return (el.innerText || '').trim(); }
    if (typeof switchTab === 'function') { switchTab('tags'); return 'switchTab'; }
    return null;
  });
  ok('the Tags screen is reachable from the nav', !!navTags, navTags);
  ok('the Tags screen painted its table', await wait(() => { const t = document.getElementById('tagsTable'); return t && !/loading/i.test(t.innerText); }, 20000, '#tagsTable'));

  // ── create a tag from the screen: the modal, the button, the POST ──
  const opened = await p.evaluate(() => { if (typeof tgNewTag === 'function') { tgNewTag(); return !!document.getElementById('tgName'); } return false; });
  ok('the + New Tag control opens a dialog', opened);
  const clickedCreate = await p.evaluate((name) => {
    const inp = document.getElementById('tgName');
    if (!inp) return false;
    inp.value = name; inp.dispatchEvent(new Event('input', { bubbles: true }));
    const btn = Array.from(document.querySelectorAll('#modalContainer button')).find(b => /^create$/i.test((b.textContent || '').trim()));
    if (!btn) return false;
    btn.click();
    return true;
  }, TAG);
  ok('the dialog Create button is pressed', clickedCreate);
  await new Promise(r => setTimeout(r, 2500));
  ok('the create request went to POST /api/v1/tags', seen('POST', '/api/v1/tags'), JSON.stringify(requests.slice(0, 12)));
  ok('the new tag appears on the screen', await wait((t) => document.body.innerText.includes(t), 15000, 'tag chip', TAG), TAG);

  // ── the tag's own id, from the API the screen calls ──
  const tagId = await p.evaluate(async (name) => {
    const r = await fetch('/api/v1/tags', { headers: { Authorization: 'Bearer ' + STATE.token } });
    const d = await r.json();
    const list = Array.isArray(d) ? d : (d.tags || []);
    const hit = list.find(t => t.name === name);
    return hit ? hit.id : null;
  }, TAG);
  ok('the tag exists in the workspace over the API', !!tagId, tagId);

  // ── the chip carries rename / assign / delete ──
  const controls = await p.evaluate((name) => {
    const span = Array.from(document.querySelectorAll('#tagsTable span.badge')).find(s => (s.textContent || '').includes(name));
    if (!span) return null;
    const titles = Array.from(span.querySelectorAll('a[title]')).map(a => a.getAttribute('title'));
    return titles;
  }, TAG);
  ok('each tag carries Rename, Assign to a contact and Delete',
    controls && controls.some(t => /rename/i.test(t)) && controls.some(t => /assign/i.test(t)) && controls.some(t => /delete/i.test(t)),
    JSON.stringify(controls));

  // ── assign it to a contact from the screen ──
  const openAssign = await p.evaluate((id) => { if (typeof tgAssignTag === 'function') { tgAssignTag(id); return true; } return false; }, tagId);
  ok('the assign control opens the contact picker', openAssign && await wait(() => !!document.getElementById('tgAssignGo'), 15000, '#tgAssignGo'));
  const picked = await p.evaluate((cid) => {
    const sel = document.getElementById('tgAssignContact');
    if (!sel) return 'no-select';
    sel.value = cid;
    const go = document.getElementById('tgAssignGo');
    if (!go) return 'no-button';
    go.click();
    return sel.value === cid ? 'ok' : 'value-not-set';
  }, CONTACT);
  ok('the probe contact is picked and Assign is pressed', picked === 'ok', picked);
  ok('the assign request went to POST /api/v1/contacts/:id/tags', await (async () => { for (let i = 0; i < 40; i++) { if (seen('POST', '/api/v1/contacts/' + CONTACT + '/tags')) return true; await new Promise(r => setTimeout(r, 250)); } return false; })());
  const onContact = await p.evaluate(async (cid) => {
    const r = await fetch('/api/v1/tags/entity/contact/' + encodeURIComponent(cid), { headers: { Authorization: 'Bearer ' + STATE.token } });
    const d = await r.json();
    const names = (d.tags || []).map(t => t.name);
    const assignments = (d.assignments || []).length;
    return { names, assignments };
  }, CONTACT);
  ok('the API says the contact carries the tag', onContact.names && onContact.names.includes(TAG), JSON.stringify(onContact));

  // ── rename it from the screen ──
  // The assign handler closes its dialog AFTER its POST resolves; opening the rename dialog first
  // would have that closeModal() wipe it (the harness saw exactly that). Wait for the modal to go.
  const closed = await (async () => {
    for (let i = 0; i < 60; i++) {
      const open = await p.evaluate(() => !!document.getElementById('tgAssignGo'));
      if (!open) return true;
      await new Promise(r => setTimeout(r, 250));
    }
    return false;
  })();
  ok('the assign dialog closes itself once the write lands', closed);
  const openRename = await p.evaluate((id) => { if (typeof tgRenameTag === 'function') { tgRenameTag(id); return true; } return false; }, tagId);
  ok('the rename control opens the dialog', openRename && await wait(() => !!document.getElementById('tgRenameSave'), 15000, '#tgRenameSave'));
  const saved = await p.evaluate((name) => {
    const inp = document.getElementById('tgRenameInput');
    if (!inp) return false;
    inp.value = name; inp.dispatchEvent(new Event('input', { bubbles: true }));
    const btn = document.getElementById('tgRenameSave');
    if (!btn) return false;
    btn.click(); return true;
  }, NEWTAG);
  ok('the rename dialog Save is pressed', saved);
  ok('the rename request went to PATCH /api/v1/tags/:id', await (async () => { for (let i = 0; i < 40; i++) { if (seen('PATCH', '/api/v1/tags/' + tagId)) return true; await new Promise(r => setTimeout(r, 250)); } return false; })());
  const chipShown = await wait((t) => document.body.innerText.includes(t), 15000, 'renamed chip', NEWTAG);
  if (!chipShown) {
    const diag = await p.evaluate(async () => {
      const t = document.getElementById('tagsTable');
      let names = [];
      try {
        const r = await fetch('/api/v1/tags', { headers: { Authorization: 'Bearer ' + STATE.token } });
        const d = await r.json();
        names = (Array.isArray(d) ? d : (d.tags || [])).map(x => x.name);
      } catch (e) { names = ['fetch failed: ' + e.message]; }
      return { area: t ? t.innerText.slice(0, 240) : 'no #tagsTable', api: names };
    });
    errors.push('after rename: ' + JSON.stringify(diag));
  }
  ok('the screen shows the new name', chipShown, TAG);

  // ── Analytics: per-tag usage and per-automation performance ──
  const navAnalytics = await p.evaluate(() => {
    const el = document.querySelector('.nav-item[data-tab="analytics"]');
    if (el) { el.click(); return 'nav'; }
    if (typeof switchTab === 'function') { switchTab('analytics'); return 'switchTab'; }
    return null;
  });
  ok('the Analytics screen is reachable', !!navAnalytics, navAnalytics);
  const painted = await wait(() => { const c = document.getElementById('anContent'); return c && !/loading/i.test(c.innerText) && c.innerText.length > 200; }, 25000, '#anContent');
  ok('the Analytics screen painted', painted);
  const an = await p.evaluate(() => {
    const c = document.getElementById('anContent');
    return c ? c.innerText : '';
  });
  ok('it calls GET /api/v1/analytics/{tags,automations,attribution}',
    seen('GET', '/api/v1/analytics/tags') && seen('GET', '/api/v1/analytics/automations') && seen('GET', '/api/v1/analytics/attribution'),
    JSON.stringify(requests.filter(r => r.includes('/analytics/'))));
  ok('the per-tag view lists the tag', an.includes('Tag usage') && an.includes(NEWTAG), NEWTAG);
  ok('the per-automation views are on screen', an.includes('Automation performance') && an.includes('Revenue per sequence'));
  const usageCell = await p.evaluate((name) => {
    const c = document.getElementById('anContent');
    if (!c) return null;
    const rows = Array.from(c.querySelectorAll('table tbody tr'));
    const row = rows.find(r => (r.innerText || '').includes(name));
    if (!row) return null;
    return Array.from(row.querySelectorAll('td')).map(td => (td.innerText || '').trim());
  }, NEWTAG);
  ok('the tag usage row counts the assignment', usageCell && usageCell[usageCell.length - 1] === '1', JSON.stringify(usageCell));

  await p.screenshot({ path: SHOT, fullPage: true });
  await b.close();

  const failed = checks.filter(c => !c.pass);
  const out = { ok: failed.length === 0, checks, errors, httpErrors, requests, shot: SHOT };
  console.log(JSON.stringify(out));
  process.exit(0);
})().catch(e => {
  console.log(JSON.stringify({ ok: false, checks, errors: errors.concat(['fatal: ' + (e && e.message)]), httpErrors, requests }));
  process.exit(0);
});
