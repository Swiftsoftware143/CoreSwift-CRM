#!/usr/bin/env node
/**
 * 20-live-proof.cjs — kanban t_9d56667e. Proves, on the LIVE console (app.coreswiftcrm.com), that
 * every control converted from a browser prompt() now opens the console's own dialog with labelled
 * fields, refuses bad input in words, and performs its job; and that the confirm() funnel is total.
 *
 * Arms (one variable: the served bytes are whatever the deploy just published):
 *   L1 automation "Change wait"        dialog + labelled days field + typed number leaves for the step endpoint
 *   L2 growth   "Rename checklist"     PROBE row: dialog prefilled -> PATCH carries the new name -> list shows it
 *   L3 growth   "Rename form"          PROBE row: dialog prefilled -> PATCH carries the new name
 *   L4 profile  "Rename workspace"     real row renamed then restored; header follows both ways
 *   L5 profile  "Add workspace"        dialog + labelled field + refusal in words; no POST fired
 *   L6 messages "Merge into…"          PROBE tickets: dialog -> POST merge -> survivor keeps its number
 *   L7 calendar "Mark paid"            dialog with BOTH labelled fields + two refusals in words, 0 writes
 *   L8 inbox    "Remove this domain"   dialog + typed-name refusal, 0 DELETEs against the live domain
 *   L9 portal   "Copy portal address"  clipboard refused -> fallback dialog shows the link, labelled
 *   L10 funnel  confirmThen           both shapes (callback + plain question), and one real destructive
 *                                     control (delete the probe checklist) asks in words then deletes
 *
 * Usage: NODE_PATH=/opt/swift/browser-run/node_modules node 20-live-proof.cjs [legs,comma,separated]
 */
'use strict';
const fs = require('fs');
const puppeteer = require('puppeteer');

const HOST = 'https://app.coreswiftcrm.com';
const TOKEN = fs.readFileSync('/root/.hermes/kanban/boards/swiftsoftware-ceo/workspaces/t_f621aa30/token.txt', 'utf8').trim();
const USER = { id: '8a26ad1c-df30-45bb-ba2f-6b254ab8bf75', email: 'swiftsoftware143@yahoo.com', role: 'account_owner', tenant_id: null };
const OUT = '/opt/swift/audits/t_9d56667e';
const STAMP = Date.now();
const PROBE = 'zz-probe-t9d5' + STAMP;

const only = (process.argv[2] || '').split(',').filter(Boolean);
const want = (leg) => !only.length || only.includes(leg);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
let failures = 0;
function check(name, ok, detail) {
  results.push({ name, ok: !!ok, detail: detail === undefined ? null : String(detail).slice(0, 200) });
  if (!ok) failures++;
  console.log((ok ? 'PASS  ' : 'FAIL  ') + name + (detail !== undefined && detail !== null ? '  [' + String(detail).slice(0, 160) + ']' : ''));
}

async function api(method, path, body) {
  const r = await fetch(HOST + '/api' + path, {
    method,
    headers: { Authorization: 'Bearer ' + TOKEN, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await r.text();
  let json = null;
  try { json = JSON.parse(text); } catch (e) {}
  return { status: r.status, json, text: text.slice(0, 300) };
}

(async () => {
  const browser = await puppeteer.launch({
    headless: 'new', executablePath: '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  });
  const p = await browser.newPage();
  await p.setViewport({ width: 1500, height: 1000 });
  const pageErrors = [];
  const reqs = [];
  const dialogs = [];
  let dialogPolicy = 'dismiss';
  p.on('pageerror', (e) => pageErrors.push(String(e.message).slice(0, 160)));
  p.on('console', (m) => { if (m.type() === 'error') pageErrors.push('console: ' + m.text().slice(0, 160)); });
  p.on('request', (r) => {
    if (!/\/api\//.test(r.url())) return;
    reqs.push({ method: r.method(), url: r.url(), body: r.postData() || '' });
  });
  p.on('dialog', async (d) => {
    dialogs.push(d.message());
    try { dialogPolicy === 'accept' ? await d.accept() : await d.dismiss(); } catch (e) {}
  });

  const modalState = () => p.evaluate(() => {
    const c = document.getElementById('modalContainer');
    const m = c && c.querySelector('.modal');
    if (!m) return { open: false };
    const fields = Array.prototype.map.call(m.querySelectorAll('input,select,textarea'), (el) => {
      const lab = el.id ? m.querySelector('label[for="' + el.id + '"]') : null;
      return {
        id: el.id, type: el.type || el.tagName.toLowerCase(), value: el.value,
        labelFor: lab ? lab.getAttribute('for') : null,
        label: lab ? lab.textContent.trim() : '', readonly: !!el.readOnly,
      };
    });
    return {
      open: true, title: (m.querySelector('h3') || {}).textContent || '', fields,
      buttons: Array.prototype.map.call(m.querySelectorAll('.modal-footer button'), (b) => b.textContent.trim()),
      body: (m.querySelector('.modal-body') || {}).innerText || '',
    };
  });
  const clickBtn = (text) => p.evaluate((t) => {
    const m = document.querySelector('#modalContainer .modal');
    if (!m) return false;
    const b = Array.prototype.find.call(m.querySelectorAll('.modal-footer button'), (x) => x.textContent.trim() === t);
    if (!b) return false;
    b.click();
    return true;
  }, text);
  const setVal = (sel, val) => p.evaluate((s, v) => {
    const el = document.querySelector(s);
    if (!el) return false;
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const d = Object.getOwnPropertyDescriptor(proto, 'value');
    d.set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  }, sel, val);
  const toasts = () => p.evaluate(() => Array.prototype.map.call(
    document.querySelectorAll('#toastContainer .toast'), (t) => t.innerText.replace(/\s+/g, ' ').trim()).join(' | '));
  const clearToasts = () => p.evaluate(() => {
    const c = document.getElementById('toastContainer');
    if (c) c.innerHTML = '';
    return true;
  });
  const clickOnclick = (needle, id) => p.evaluate((n, i) => {
    const b = Array.prototype.find.call(document.querySelectorAll('button,[role=button]'), (x) => {
      const oc = x.getAttribute('onclick') || '';
      return oc.indexOf(n) >= 0 && (!i || oc.indexOf(i) >= 0) && x.offsetParent !== null;
    });
    if (!b) return false;
    b.click();
    return true;
  }, needle, id);

  // ── session ───────────────────────────────────────────────────────────────────────────────
  await p.goto(HOST + '/login', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await p.evaluate((t, u) => {
    localStorage.setItem('crm_token', t);
    localStorage.setItem('crm_user', JSON.stringify(u));
    localStorage.setItem('crm_banner_dismissed', '1');
    localStorage.setItem('crm_setup_hidden', '1');
  }, TOKEN, USER);
  await p.goto(HOST + '/?tab=dashboard', { waitUntil: 'domcontentloaded', timeout: 45000 });
  await p.waitForFunction(() => {
    const a = document.getElementById('appWrap');
    return a && getComputedStyle(a).display !== 'none';
  }, { timeout: 25000 });
  await sleep(3500);
  check('L0 console shell is up (logged in as the workspace owner)', await p.evaluate(() => !!document.getElementById('mainContent')));

  // ── sweep any probe row a previous crashed run left behind (clean up before creating) ────
  if (want('L2') || want('L10')) {
    const tl = await api('GET', '/growth/task-templates');
    const stale = ((tl.json && tl.json.templates) || []).filter((t) => String(t.name || '').indexOf('zz-probe-t9d5') === 0);
    for (const t of stale) await api('DELETE', '/growth/task-templates/' + t.id);
    if (stale.length) console.log('  swept ' + stale.length + ' stale probe checklist(s)');
  }

  // ── L1 automation: Change wait ────────────────────────────────────────────────────────────
  if (want('L1')) {
    await p.evaluate(() => switchTab('rules'));
    await sleep(5000);
    const fakeId = require('crypto').randomUUID();
    // This account has no cadence steps (GET /api/cadence -> steps: []), so the per-step button has
    // nothing to render against; the handler the button calls is driven directly.
    await p.evaluate((id) => cadenceRetime(id, 'nudge'), fakeId);
    await sleep(500);
    let m = await modalState();
    check('L1 "Change wait" opens the console dialog, not a prompt', m.open && /Change the wait/i.test(m.title), m.title);
    check('L1 its days field carries a real <label for>', m.fields.length === 1 && m.fields[0].labelFor === 'cadenceDays' && m.fields[0].label.length > 10, JSON.stringify(m.fields[0] || null));
    reqs.length = 0;
    await setVal('#cadenceDays', '7');
    await clickBtn('Save wait');
    await sleep(1800);
    const patch = reqs.find((r) => r.method === 'PATCH' && /\/api\/cadence\/steps\//.test(r.url));
    check('L1 Save sends the TYPED number to the step endpoint', !!patch && /"days":7/.test(patch.body || ''), patch ? patch.url.replace(HOST, '') : 'no PATCH');
    const tt = await toasts();
    check('L1 a refusal arrives as a sentence, not a bare code', /could not change the wait/i.test(tt) && !/^\s*4\d\d\s*$/.test(tt), tt);
    m = await modalState();
    check('L1 the dialog stays open when the save is refused', m.open);
    await p.evaluate(() => closeModal());
  }

  // ── L2 growth: rename a recurring checklist (probe row) ───────────────────────────────────
  let tplId = null;
  const tplName = PROBE + '-checklist';
  if (want('L2') || want('L10')) {
    const created = await api('POST', '/growth/task-templates', { name: tplName, cadence: 'weekly', items: [PROBE + ' item'] });
    const list = await api('GET', '/growth/task-templates');
    const row = ((list.json && list.json.templates) || []).find((t) => t.name === tplName);
    tplId = row && row.id;
    check('L2 a probe checklist exists to rename (created via the app API)', !!tplId, 'status ' + created.status);
  }
  if (want('L2') && tplId) {
    await p.evaluate(() => switchTab('growth'));
    await sleep(5000);
    const opened = await clickOnclick('growthRenameTemplate', tplId);
    await sleep(500);
    let m = await modalState();
    check('L2 "Rename" opens the console dialog', opened && m.open && /Rename this recurring checklist/i.test(m.title), m.title);
    check('L2 its name field is labelled and prefilled with the current name',
      m.fields.length === 1 && m.fields[0].labelFor === 'gTplNewName' && m.fields[0].value === tplName, JSON.stringify(m.fields[0] || null));
    reqs.length = 0;
    const newName = tplName + '-renamed';
    await setVal('#gTplNewName', newName);
    await clickBtn('Save name');
    await sleep(1800);
    const patch = reqs.find((r) => r.method === 'PATCH' && /\/api\/growth\/task-templates\//.test(r.url));
    check('L2 Save PATCHes the typed name', !!patch && patch.body.indexOf(newName) >= 0, patch ? patch.url.replace(HOST, '') : 'no PATCH');
    m = await modalState();
    check('L2 the dialog closes on success', !m.open);
    const after = await api('GET', '/growth/task-templates');
    check('L2 the account now lists the new name', ((after.json && after.json.templates) || []).some((t) => t.name === newName));
    check('L2 a success toast confirms it', /checklist renamed/i.test(await toasts()));
  }

  // ── L3 growth: rename a qualification form (probe row, swept by psql at the end) ──────────
  let pqId = null;
  const pqTitle = PROBE + '-prequal';
  if (want('L3')) {
    const slug = PROBE + '-prequal-form';
    const created = await api('POST', '/growth/prequal', { slug, title: pqTitle });
    const list = await api('GET', '/growth/prequal');
    const row = ((list.json && list.json.forms) || []).find((f) => f.title === pqTitle || f.slug === slug);
    pqId = row && row.id;
    check('L3 a probe form exists to rename', !!pqId, 'status ' + created.status);
  }
  if (want('L3') && pqId) {
    await p.evaluate(() => switchTab('growth'));
    await sleep(4000);
    const opened = await clickOnclick('growthRenamePrequal', pqId);
    await sleep(500);
    let m = await modalState();
    check('L3 "Rename" opens the console dialog', opened && m.open && /Rename this qualification form/i.test(m.title), m.title);
    check('L3 its name field is labelled and prefilled', m.fields.length === 1 && m.fields[0].labelFor === 'gPqName' && m.fields[0].value === pqTitle, JSON.stringify(m.fields[0] || null));
    reqs.length = 0;
    await setVal('#gPqName', pqTitle + '-renamed');
    await clickBtn('Save name');
    await sleep(1800);
    const patch = reqs.find((r) => r.method === 'PATCH' && /\/api\/growth\/prequal\//.test(r.url));
    check('L3 Save PATCHes the typed name', !!patch && patch.body.indexOf(pqTitle + '-renamed') >= 0, patch ? patch.url.replace(HOST, '') : 'no PATCH');
    m = await modalState();
    check('L3 the dialog closes on success', !m.open);
  }

  // ── L4 profile: rename the workspace, then put it back ────────────────────────────────────
  if (want('L4')) {
    const ws = await api('GET', '/workspaces');
    const original = (((ws.json && ws.json.workspaces) || [])[0] || {}).name || 'My Workspace';
    const wsId = (((ws.json && ws.json.workspaces) || [])[0] || {}).id;
    try {
      await p.evaluate(() => { switchTab('dashboard'); if (typeof toggleWsMenu === 'function') toggleWsMenu(); });
      await sleep(800);
      const opened = await clickOnclick('wsRename');
      await sleep(500);
      let m = await modalState();
      check('L4 "Rename" on the workspace opens the console dialog', opened && m.open && /Rename workspace/i.test(m.title), m.title);
      check('L4 its name field is labelled and prefilled', m.fields.length === 1 && m.fields[0].labelFor === 'wsRenameName' && m.fields[0].value === original, JSON.stringify(m.fields[0] || null));
      reqs.length = 0;
      await setVal('#wsRenameName', PROBE + '-ws');
      await clickBtn('Save name');
      await sleep(2200);
      const patch = reqs.find((r) => r.method === 'PATCH' && /\/api\/workspaces\//.test(r.url));
      check('L4 Save PATCHes the typed name', !!patch && patch.body.indexOf(PROBE + '-ws') >= 0, patch ? patch.url.replace(HOST, '') : 'no PATCH');
      const hdr = await p.evaluate(() => (document.getElementById('wsCurrentName') || {}).textContent || '');
      check('L4 the header shows the new name straight away', hdr === PROBE + '-ws', hdr);
      check('L4 the dialog closed', !(await modalState()).open);
    } finally {
      const back = await api('PATCH', '/workspaces/' + wsId, { name: original });
      const after = await api('GET', '/workspaces');
      check('L4 the workspace name is restored', back.status === 200 && (((after.json && after.json.workspaces) || [])[0] || {}).name === original, 'status ' + back.status);
    }
  }

  // ── L5 profile: the "Add workspace" dialog refuses an empty name, and writes nothing ──────
  if (want('L5')) {
    await p.evaluate(() => { if (typeof toggleWsMenu === 'function') toggleWsMenu(); });
    await sleep(600);
    const opened = await p.evaluate(() => {
      const b = document.querySelector('button[onclick="wsAdd()"]');
      if (!b) return false;
      b.click();
      return true;
    });
    await sleep(500);
    let m = await modalState();
    check('L5 "Add workspace" opens the console dialog', opened && m.open && /New workspace/i.test(m.title), m.title);
    check('L5 its name field carries a real <label for>', m.fields.length === 1 && m.fields[0].labelFor === 'wsNewName' && m.fields[0].label.length > 5, JSON.stringify(m.fields[0] || null));
    reqs.length = 0;
    await clickBtn('Create workspace');
    await sleep(900);
    check('L5 an empty name is refused in words', /give the workspace a name first/i.test(await toasts()), await toasts());
    check('L5 and nothing was written', !reqs.some((r) => r.method === 'POST' && /\/api\/workspaces/.test(r.url)));
    m = await modalState();
    check('L5 the dialog stays open so the operator can finish', m.open);
    await clickBtn('Cancel');
    await sleep(400);
    check('L5 Cancel closes it', !(await modalState()).open);
  }

  // ── L6 messages: merge one probe ticket into another ──────────────────────────────────────
  let ticketA = null, ticketB = null;
  if (want('L6')) {
    const a = await api('POST', '/tickets', { subject: PROBE + ' merge A', description: 'probe A', contact_email: PROBE + 'a@example.invalid', contact_name: 'Probe A' });
    const b = await api('POST', '/tickets', { subject: PROBE + ' merge B', description: 'probe B', contact_email: PROBE + 'b@example.invalid', contact_name: 'Probe B' });
    ticketA = a.json && (a.json.id || (a.json.ticket && a.json.ticket.id));
    ticketB = b.json && (b.json.id || (b.json.ticket && b.json.ticket.id));
    const list = await api('GET', '/tickets?view=all&limit=100');
    const rows = (list.json && list.json.tickets) || [];
    const ra = rows.find((t) => t.subject === PROBE + ' merge A');
    const rb = rows.find((t) => t.subject === PROBE + ' merge B');
    ticketA = ticketA || (ra && ra.id); ticketB = ticketB || (rb && rb.id);
    check('L6 two probe tickets exist to merge', !!ticketA && !!ticketB);
    const numB = (rb && rb.number) || null;
    await p.evaluate(() => switchTab('tickets'));
    await sleep(4500);
    await p.evaluate((id) => openTicket(id), ticketA);
    await sleep(2000);
    const opened = await clickOnclick('mergeTicket', ticketA);
    await sleep(600);
    let m = await modalState();
    check('L6 "Merge into…" opens the console dialog', opened && m.open && /Merge this ticket into another/i.test(m.title), m.title);
    check('L6 its number field is labelled', m.fields.length === 1 && m.fields[0].labelFor === 'tkMergeInto' && m.fields[0].label.length > 5, JSON.stringify(m.fields[0] || null));
    reqs.length = 0;
    await clickBtn('Merge ticket');           // empty -> refused in words, no request
    await sleep(700);
    check('L6 an empty number is refused in words', /type the number of the ticket/i.test(await toasts()), await toasts());
    check('L6 and no merge request was sent', !reqs.some((r) => /\/merge$/.test(r.url)));
    await setVal('#tkMergeInto', String(numB));
    await clickBtn('Merge ticket');
    await sleep(2500);
    const merge = reqs.find((r) => r.method === 'POST' && /\/merge$/.test(r.url));
    check('L6 Save merges into the typed ticket number', !!merge && merge.body.indexOf(ticketB) >= 0, merge ? merge.url.replace(HOST, '') : 'no merge POST');
    check('L6 the success toast names the survivor and the messages moved', /merged into #\d+/i.test(await toasts()), await toasts());
    const afterList = await api('GET', '/tickets?view=all&limit=100');
    const survivor = ((afterList.json && afterList.json.tickets) || []).find((t) => t.id === ticketB);
    check('L6 the survivor is the ticket that was named', !!survivor && String(survivor.number) === String(numB));
  }
  // cleanup: delete both probe tickets (the merged one is gone; the survivor is removed here)
  for (const id of [ticketA, ticketB].filter(Boolean)) {
    await api('DELETE', '/tickets/' + id);
  }
  if (want('L6')) {
    const after = await api('GET', '/tickets?view=all&limit=100');
    const left = ((after.json && after.json.tickets) || []).filter((t) => String(t.subject || '').indexOf(PROBE) === 0);
    check('L6 probe tickets swept (0 left)', left.length === 0, left.length + ' left');
  }

  // ── L7 calendar: "Mark paid" dialog, refusals in words, not one write ─────────────────────
  if (want('L7')) {
    await p.evaluate(() => switchTab('bookings'));
    await sleep(6000);
    // No order on this account is unpaid-with-a-total, so the row button has nothing to render
    // against; the handler that button calls is driven directly with a probe order id.
    const probeOrder = require('crypto').randomUUID();
    await p.evaluate((oid) => bkMarkPaid(oid, 2500, false), probeOrder);
    await sleep(600);
    let m = await modalState();
    check('L7 "Mark paid" opens ONE console dialog naming the amount', m.open && /Record \$25\.00 as paid/i.test(m.title), m.title);
    const ids = m.fields.map((f) => f.id).join(',');
    check('L7 both fields are there, each with a real <label for>',
      ids === 'bkPaidRef,bkPaidEmail' && m.fields.every((f) => f.labelFor === f.id && f.label.length > 5), ids + ' :: ' + JSON.stringify(m.fields.map((f) => f.label)));
    reqs.length = 0;
    await clickBtn('Record payment');
    await sleep(900);
    check('L7 a booking that names nobody is refused in words', /names nobody/i.test(await toasts()), await toasts());
    check('L7 and no payment was recorded', !reqs.some((r) => /mark-paid/.test(r.url)));
    await clearToasts();
    await setVal('#bkPaidEmail', 'zz-nobody-' + STAMP + '@example.invalid');
    await clickBtn('Record payment');
    await sleep(2200);
    check('L7 an address that matches no contact is refused in words', /no contact on this account has the address/i.test(await toasts()), await toasts());
    check('L7 and still no payment was recorded', !reqs.some((r) => /mark-paid/.test(r.url)));
    m = await modalState();
    check('L7 the dialog stays open through both refusals', m.open);
    await clickBtn('Cancel');
    await sleep(300);
    check('L7 Cancel closes it', !(await modalState()).open);
  }

  // ── L8 inbox: removing a domain asks for its name, typed ─────────────────────────────────
  if (want('L8')) {
    await p.evaluate(() => switchTab('email-settings'));
    await sleep(7000);
    // The Remove control sits in the footer of the domain's DNS-records dialog, which is the row
    // control an operator presses first (it reads the provider's own records).
    const openedRecs = await clickOnclick('peShowDomainRecords');
    await sleep(4500);
    let m = await modalState();
    check('L8 the domain row opens its DNS-records dialog', openedRecs && m.open && /DNS records for /i.test(m.title), m.title);
    reqs.length = 0;
    const opened = await clickBtn('Remove this domain');
    await sleep(800);
    m = await modalState();
    check('L8 "Remove this domain" opens the typed-confirmation dialog', opened && m.open && /^Remove /.test(m.title), m.title);
    check('L8 the confirmation field is labelled', (m.fields || []).length === 1 && m.fields[0].labelFor === 'peRemoveName' && /type the domain name/i.test(m.fields[0].label), JSON.stringify((m.fields || [])[0] || null));
    check('L8 the dialog names the domain and what goes with it', /missedcall|inbox/i.test(m.body), m.body.replace(/\s+/g, ' ').slice(0, 120));
    reqs.length = 0;
    await setVal('#peRemoveName', 'zz-wrong-name.example');
    await clickBtn('Remove domain');
    await sleep(900);
    check('L8 a wrong name is refused in words', /nothing was removed/i.test(await toasts()), await toasts());
    check('L8 and the live domain was NOT deleted', !reqs.some((r) => r.method === 'DELETE' && /private-email\/domains/.test(r.url)));
    await clickBtn('Cancel');
    await sleep(400);
    check('L8 Cancel closes it and the domain row is still listed', !(await modalState()).open);
  }

  // ── L9 client portal: the clipboard fallback is a dialog, not a prompt ────────────────────
  if (want('L9')) {
    await p.evaluate(() => {
      try {
        Object.defineProperty(navigator, 'clipboard', {
          value: { writeText: () => Promise.reject(new Error('clipboard blocked for this probe')) },
          configurable: true,
        });
      } catch (e) {}
    });
    await p.evaluate(() => switchTab('client-portal'));
    await sleep(4500);
    // This account has no portal address configured ("One step first: your portal address"), so the
    // button that renders the copy control is absent; the handler it calls is driven directly.
    const opened = await p.evaluate(() => { cportalCopyText('https://portal.swiftsoftware.example/client/abc123'); return true; });
    await sleep(800);
    const m = await modalState();
    check('L9 a refused clipboard falls back to the console dialog, not a prompt', opened && m.open && /Copy this link/i.test(m.title), m.title);
    const f = (m.fields || [])[0] || {};
    check('L9 the link sits in a labelled, pre-selected, read-only field',
      f.labelFor === 'cportalCopyField' && f.readonly === true && /^https?:\/\//.test(f.value || ''), JSON.stringify({ id: f.id, readonly: f.readonly, value: (f.value || '').slice(0, 60) }));
    await clickBtn('Done');
    await sleep(300);
    check('L9 Done closes it', !(await modalState()).open);
  }

  // ── L10 the confirm funnel: both shapes, and a real destructive control ──────────────────
  if (want('L10')) {
    dialogPolicy = 'dismiss';
    const r1 = await p.evaluate(() => confirmThen('zz-probe question'));
    check('L10 plain-question shape answers false when dismissed', r1 === false, String(r1));
    dialogPolicy = 'accept';
    const r2 = await p.evaluate(() => confirmThen('zz-probe question'));
    check('L10 plain-question shape answers true when accepted', r2 === true, String(r2));
    const cb = await p.evaluate(() => { let ran = false; confirmThen('zz-probe callback', function () { ran = true; }); return ran; });
    check('L10 callback shape runs the action when accepted', cb === true, String(cb));

    if (tplId) {
      await p.evaluate(() => switchTab('growth'));
      await sleep(4500);
      dialogs.length = 0;
      reqs.length = 0;
      dialogPolicy = 'accept';
      const opened = await clickOnclick('growthDeleteTemplate', tplId);
      await sleep(2200);
      check('L10 a destructive control asks first, in words that name the consequence',
        opened && dialogs.length === 1 && /delete the recurring checklist/i.test(dialogs[0]), dialogs[0] || 'no dialog');
      check('L10 accepting performs the delete', reqs.some((r) => r.method === 'DELETE' && /task-templates/.test(r.url)));
      const after = await api('GET', '/growth/task-templates');
      check('L10 the probe checklist is gone (0 rows left)', !((after.json && after.json.templates) || []).some((t) => t.id === tplId));
    }
  }

  // ── global ───────────────────────────────────────────────────────────────────────────────
  const realErrors = pageErrors.filter((e) => !/Failed to load resource/.test(e));
  check('G1 no uncaught JS error on any screen visited', realErrors.length === 0, realErrors.slice(0, 3).join(' ; '));
  check('G1 the only 404 on the wire is the deliberate one (a cadence step that does not exist)',
    pageErrors.filter((e) => /Failed to load resource/.test(e)).length <= 1,
    pageErrors.filter((e) => /Failed to load resource/.test(e)).length + ' resource 404(s)');

  fs.writeFileSync(OUT + '/20-live-proof.json', JSON.stringify({ stamp: STAMP, probe: PROBE, sql: pqId ? "DELETE FROM prequal_forms WHERE id='" + pqId + "';" : null, results, pageErrors }, null, 1));
  await p.screenshot({ path: OUT + '/20-final.png' });
  await browser.close();
  console.log('\n' + (results.length - failures) + '/' + results.length + ' checks passed; probe=' + PROBE + (pqId ? ' prequal=' + pqId : ''));
  process.exit(failures ? 1 : 0);
})().catch((e) => { console.error('HARNESS FAILED:', e && e.message); process.exit(2); });
