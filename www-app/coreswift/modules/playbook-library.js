/* CoreSwift console module: the playbook library (v5)
 * THE PLAYBOOK LIBRARY (kanban t_0a9c4d69, Card 18): 80 playbooks, 9 categories, 16 packs. The
 * Library tab "Playbook library" — browse, read what a playbook does and what its messages say
 * with YOUR answers filled in, install it as drafts, and turn it on only when every gate is met.
 *
 * One screen: Categories -> playbooks -> detail. "Your details" holds the four answers every
 * message reuses. Installed playbooks can be turned on (the only door that makes one send) or
 * back to draft. Admin-only extras appear when the server answers them: "Install into" another
 * account, the tier map, and the release gates (law / dental / pharmacy hidden until confirmed).
 */

let PLB_DATA = null;
let PLB_DETAIL = null;
let PLB_CODE = null;
let PLB_MSG = '';
let PLB_MSG_BAD = false;
let PLB_CATEGORY = 'All';
let PLB_FILTER = { industry: '', goal: '', q: '' };
let PLB_ANSWERS = { business: '', service: '', link: '', sender: '', industry: '' };
let PLB_ACCOUNTS = null;
let PLB_GATES = null;
let PLB_UPDATES = null;
let PLB_INTO = '';
let PLB_CHECK_WHO = '';
let PLB_GATE_WHO = '';
let PLB_REPORT = null;
let PLB_SENDING_CAP = 25;

function plbShell() {
  return pageHeader('Playbook library',
      'Browse the playbook library, read what each one does, install it as drafts and turn it on when you are ready. ' +
      'The answers you save under Your details are filled into every message. Nothing sends until you turn a playbook on, ' +
      'and a playbook with a Check first note cannot be turned on until a person confirms it.',
      '<button class="btn btn-secondary btn-sm" onclick="plbLoad()">\u21bb Reload</button>') +
    '<div id="plbWrap"><div class="loading-wrap"><div class="spinner"></div> Loading the playbook library...</div></div>';
}

function plbEsc(v) { return escapeHtml(String(v === null || v === undefined ? '' : v)); }

function plbSay(msg, bad) { PLB_MSG = msg || ''; PLB_MSG_BAD = !!bad; }

async function plbLoad() {
  try {
    const qs = [];
    if (PLB_FILTER.industry) qs.push('industry=' + encodeURIComponent(PLB_FILTER.industry));
    if (PLB_FILTER.goal) qs.push('goal=' + encodeURIComponent(PLB_FILTER.goal));
    if (PLB_FILTER.q) qs.push('q=' + encodeURIComponent(PLB_FILTER.q));
    const res = await API.get('/playbook-library/catalog' + (qs.length ? '?' + qs.join('&') : ''));
    PLB_DATA = res;
    PLB_ANSWERS = res.answers || PLB_ANSWERS;
    try { PLB_UPDATES = await API.get('/playbook-library/updates'); } catch (_) { PLB_UPDATES = null; }
    try { PLB_ACCOUNTS = await API.get('/playbook-library/accounts'); } catch (_) { PLB_ACCOUNTS = null; }
    try { PLB_GATES = await API.get('/playbook-library/gates'); } catch (_) { PLB_GATES = null; }
    try { PLB_REPORT = await API.get('/playbook-library/report'); } catch (e) { PLB_REPORT = { error: (e && e.message) || 'The playbook results report is on Professional and up.' }; }
    plbRender();
  } catch (e) {
    const wrap = document.getElementById('plbWrap');
    if (wrap) wrap.innerHTML = '<div class="config-desc" role="alert">The playbook library could not be loaded: ' + plbEsc(e.message || e) + '</div>';
  }
}

function plbCategoriesByCount() {
  return (PLB_DATA && PLB_DATA.categories) || [];
}

function plbFiltered() {
  const rows = (PLB_DATA && PLB_DATA.playbooks) || [];
  return rows.filter(function (p) {
    if (PLB_CATEGORY !== 'All' && p.category !== PLB_CATEGORY) {
      // A general playbook is offered inside a special category unless that category hides it.
      if (!(p.category === 'Any business' && p.hidden_general_in && p.hidden_general_in.indexOf(PLB_CATEGORY) === -1)) {
        return false;
      }
      if (PLB_CATEGORY === 'Government contracting') return false;
    }
    if (PLB_CATEGORY === 'All' && p.category === 'Any business' && PLB_FILTER.industry) return true;
    return true;
  });
}

function plbSendingPanel() {
  const s = PLB_DATA && PLB_DATA.sending;
  if (!s) return '';
  PLB_SENDING_CAP = s.daily_enroll_cap || 25;
  const on = !!s.on;
  return '<div class="panel" style="margin-bottom:16px">' +
    '<h3 style="margin-top:0">Message sending</h3>' +
    '<p class="config-desc">Milestone playbooks install as drafts. Tasks for your team are live as soon as a playbook is on; ' +
    'nothing goes to a customer until sending is ON here. Time-based triggers enrol at most ' + plbEsc(s.daily_enroll_cap) +
    ' contacts a day per account (editable).</p>' +
    '<p class="config-desc" role="status">Sending is <strong>' + (on ? 'ON' : 'OFF') + '</strong>.</p>' +
    '<label for="plb_sendcap" style="font-size:12px;color:var(--text-secondary);margin-right:6px">Contacts a day for time-based triggers</label>' +
    '<input id="plb_sendcap" type="number" min="1" max="5000" value="' + plbEsc(s.daily_enroll_cap || 25) + '" oninput="PLB_SENDING_CAP=parseInt(this.value,10)||25" style="width:90px;margin-right:10px">' +
    '<button type="button" class="btn btn-sm ' + (on ? 'btn-secondary' : 'btn-primary') + '" onclick="plbSaveSending(' + (on ? 'false' : 'true') + ')">' +
      (on ? 'Turn customer sending off' : 'Turn customer sending on') + '</button>' +
    '</div>';
}

async function plbSaveSending(on) {
  try {
    const res = await API.put('/playbook-library/sending', { on: !!on, daily_enroll_cap: PLB_SENDING_CAP || 25 });
    plbSay(res.note || ('Sending is now ' + (on ? 'ON' : 'OFF') + '.'), false);
    await plbLoad();
  } catch (e) { plbSay(e.message || 'The sending switch was not saved', true); plbRender(); }
}

function plbAnswersPanel() {
  const a = PLB_ANSWERS || {};
  const fields = [['business', 'Business name'], ['service', 'Main service'], ['link', 'Booking link'], ['sender', 'Who messages come from']];
  const industries = ['', 'Any industry'];
  plbCategoriesByCount().forEach(function (c) { (c.industries || []).forEach(function (i) { if (industries.indexOf(i) === -1) industries.push(i); }); });
  const missing = (PLB_DATA && PLB_DATA.account && PLB_DATA.account.missing_answers) || [];
  return '<div class="panel" style="margin-bottom:16px">' +
    '<h3 style="margin-top:0">Your details</h3>' +
    '<p class="config-desc">These answers are filled into every message the library installs for this account: {business}, {service}, {link} and {sender}. ' +
    (missing.length ? 'Still to fill in: ' + plbEsc(missing.join(', ')) + '.' : 'All four are saved.') + '</p>' +
    fields.map(function (f) {
      return '<label for="plb_' + f[0] + '" style="display:block;margin:6px 0 2px;font-size:12px;color:var(--text-secondary)">' + plbEsc(f[1]) + '</label>' +
        '<input id="plb_' + f[0] + '" type="text" value="' + escapeHtmlAttr(a[f[0]] || '') + '" oninput="PLB_ANSWERS.' + f[0] + '=this.value" style="width:100%;max-width:520px">';
    }).join('') +
    '<label for="plb_industry" style="display:block;margin:6px 0 2px;font-size:12px;color:var(--text-secondary)">Your industry (optional — referral rewards stay off in Real estate, Law office, Dental and medical and Pharmacy)</label>' +
    '<select id="plb_industry" onchange="PLB_ANSWERS.industry=this.value" style="max-width:320px">' +
    industries.map(function (i) {
      return '<option value="' + escapeHtmlAttr(i) + '"' + ((a.industry || '') === i ? ' selected' : '') + '>' + plbEsc(i === '' ? 'Not set' : i) + '</option>';
    }).join('') + '</select>' +
    '<div style="margin-top:10px"><button type="button" class="btn btn-primary btn-sm" onclick="plbSaveAnswers()">Save your details</button></div>' +
    '</div>';
}

async function plbSaveAnswers() {
  try {
    const res = await API.put('/playbook-library/answers', {
      business: PLB_ANSWERS.business || '', service: PLB_ANSWERS.service || '',
      link: PLB_ANSWERS.link || '', sender: PLB_ANSWERS.sender || '', industry: PLB_ANSWERS.industry || ''
    });
    PLB_ANSWERS = res.answers || PLB_ANSWERS;
    plbSay('Your details are saved. They are filled into every playbook you install from now on.', false);
    await plbLoad();
  } catch (e) { plbSay(e.message || 'Your details were not saved', true); plbRender(); }
}

function plbIntoPicker() {
  if (!PLB_ACCOUNTS || !PLB_ACCOUNTS.accounts) return '';
  const opts = ['<option value="">This account</option>'].concat((PLB_ACCOUNTS.accounts || []).map(function (a) {
    return '<option value="' + escapeHtmlAttr(a.account_id) + '"' + (PLB_INTO === a.account_id ? ' selected' : '') + '>' +
      plbEsc(a.name + (a.industry ? ' — ' + a.industry : '')) + '</option>';
  }));
  return '<label for="plbInto" style="font-size:12px;color:var(--text-secondary);margin-right:6px">Install into</label>' +
    '<select id="plbInto" onchange="PLB_INTO=this.value;plbRender()">' + opts.join('') + '</select> ';
}

function plbCatRow() {
  const cats = plbCategoriesByCount();
  const all = (PLB_DATA && PLB_DATA.totals && PLB_DATA.totals.playbooks) || 0;
  const btn = function (name, count) {
    const on = PLB_CATEGORY === name;
    return '<button type="button" class="btn btn-sm ' + (on ? 'btn-primary' : 'btn-secondary') + '" aria-pressed="' + (on ? 'true' : 'false') + '" ' +
      'onclick="PLB_CATEGORY=' + JSON.stringify(name).replace(/"/g, '&quot;') + ';plbRender()" style="margin:2px">' + plbEsc(name) + ' (' + count + ')</button>';
  };
  return '<div role="group" aria-label="Categories" style="margin-bottom:10px">' + btn('All', all) +
    cats.map(function (c) { return btn(c.name, c.count); }).join('') + '</div>';
}

function plbFilterRow() {
  const rows = (PLB_DATA && PLB_DATA.playbooks) || [];
  const industries = [];
  const goals = [];
  rows.forEach(function (p) { if (industries.indexOf(p.industry) === -1) industries.push(p.industry); if (goals.indexOf(p.goal) === -1) goals.push(p.goal); });
  const sel = function (id, first, list, cur, handler) {
    return '<select id="' + id + '" onchange="' + handler + '" style="margin-right:8px;max-width:220px">' +
      '<option value="">' + first + '</option>' + list.map(function (v) {
        return '<option value="' + escapeHtmlAttr(v) + '"' + (cur === v ? ' selected' : '') + '>' + plbEsc(v) + '</option>';
      }).join('') + '</select>';
  };
  return '<div style="margin-bottom:12px">' +
    sel('plbInd', 'All industries', industries, PLB_FILTER.industry, "PLB_FILTER.industry=this.value;plbLoad()") +
    sel('plbGoal', 'All goals', goals, PLB_FILTER.goal, "PLB_FILTER.goal=this.value;plbLoad()") +
    '<input id="plbSearch" type="search" placeholder="Search playbooks" value="' + escapeHtmlAttr(PLB_FILTER.q || '') + '" oninput="PLB_FILTER.q=this.value;plbRenderList()" style="max-width:240px">' +
    '</div>';
}

function plbPackCards() {
  const packs = ((PLB_DATA && PLB_DATA.packs) || []).filter(function (p) { return !p.hidden; });
  if (PLB_CATEGORY === 'All' && !PLB_FILTER.industry) return '';
  const show = packs.filter(function (p) {
    if (PLB_FILTER.industry) return p.industry === PLB_FILTER.industry;
    if (!PLB_CATEGORY || PLB_CATEGORY === 'All') return false;
    const cat = (PLB_DATA.categories || []).find(function (c) { return c.name === PLB_CATEGORY; });
    return cat && (cat.industries || []).indexOf(p.industry) !== -1 && !p.trade;
  });
  if (!show.length) return '';
  return '<div style="margin:14px 0"><h3 style="margin:0 0 6px">Packs</h3>' + show.map(function (p) {
    return '<div class="panel" style="margin-bottom:8px;padding:10px">' +
      '<strong>' + plbEsc(p.name) + '</strong> <span class="config-desc">(' + p.count + ' playbooks' + (p.installed ? ' · installed' : '') + ')</span>' +
      '<p class="config-desc" style="margin:4px 0">' + plbEsc(p.about) + '</p>' +
      '<details><summary>See all ' + p.count + ' playbooks</summary><ul>' + (p.includes || []).map(function (n) { return '<li>' + plbEsc(n) + '</li>'; }).join('') + '</ul></details>' +
      (p.installed ? '<p class="config-desc">Already installed — installing it again adds nothing.</p>' :
        (p.locked ? '<p class="config-desc">' + plbEsc(p.locked_reason || '') + '</p>' :
          '<button type="button" class="btn btn-primary btn-sm" onclick="plbInstallPack(' + JSON.stringify(p.code).replace(/"/g, '&quot;') + ')">Install full pack as draft</button>')) +
      '</div>';
  }).join('') + '</div>';
}

function plbRenderList() {
  const box = document.getElementById('plbList');
  if (!box) return;
  let rows = plbFiltered().filter(function (p) {
    if (!PLB_FILTER.q) return true;
    const hay = (p.name + ' ' + p.about + ' ' + p.industry + ' ' + p.category).toLowerCase();
    return hay.indexOf(String(PLB_FILTER.q).toLowerCase()) !== -1;
  });
  if (PLB_FILTER.industry) rows = rows.filter(function (p) { return p.industry === PLB_FILTER.industry; });
  if (PLB_FILTER.goal) rows = rows.filter(function (p) { return p.goal === PLB_FILTER.goal; });
  if (PLB_CATEGORY !== 'All') {
    rows = rows.filter(function (p) {
      return p.category === PLB_CATEGORY || (p.category === 'Any business' && (p.hidden_general_in || []).indexOf(PLB_CATEGORY) === -1 && PLB_CATEGORY !== 'Government contracting');
    });
  }
  const count = document.getElementById('plbCount');
  if (count) count.textContent = rows.length ? rows.length + (rows.length === 1 ? ' playbook' : ' playbooks') : 'No playbooks match. Try another category or goal.';
  if (!rows.length) { box.innerHTML = ''; return; }
  const groups = [];
  rows.forEach(function (p) {
    let g = groups.find(function (x) { return x.name === p.category; });
    if (!g) { g = { name: p.category, items: [] }; groups.push(g); }
    g.items.push(p);
  });
  box.innerHTML = groups.map(function (g) {
    return '<h3 style="margin:14px 0 6px">' + plbEsc(g.name === 'Any business' && PLB_CATEGORY !== 'All' ? 'Also works for you' : g.name) + '</h3>' +
      g.items.map(function (p) {
        const on = PLB_CODE === p.code;
        const tags = '<span class="config-desc">' + plbEsc(p.industry) + ' · ' + plbEsc(p.goal) + (p.installed ? ' · installed' : '') + (p.activated ? ' · on' : '') + (p.locked ? ' · ' + plbEsc(p.min_plan) + ' and up' : '') + '</span>';
        return '<button type="button" class="btn ' + (on ? 'btn-primary' : 'btn-secondary') + '" aria-pressed="' + (on ? 'true' : 'false') + '" ' +
          'onclick="plbOpen(' + JSON.stringify(p.code).replace(/"/g, '&quot;') + ')" style="display:block;width:100%;text-align:left;margin-bottom:6px">' +
          '<strong>' + plbEsc(p.name) + '</strong><br>' + plbEsc(p.about) + '<br>' + tags + '</button>';
      }).join('');
  }).join('');
}

function plbMessagesHtml(d) {
  return (d.messages || []).map(function (m) {
    return '<div class="panel" style="padding:10px;margin-bottom:8px">' +
      '<div class="config-desc">' + plbEsc(m.kind) + ' · ' + plbEsc(m.when) + '</div>' +
      (m.subject ? '<p style="margin:4px 0"><strong>' + plbEsc(m.subject) + '</strong></p>' : '') +
      '<p style="margin:4px 0;white-space:pre-wrap">' + plbEsc(m.body) + '</p></div>';
  }).join('');
}

function plbDetailHtml() {
  const d = PLB_DETAIL;
  if (!d) return '<p class="config-desc">Pick a playbook on the left to read what it does and what its messages say.</p>';
  const facts = [['Pipeline', d.pipeline], ['Automations', d.automations], ['Stops when', d.stops], ['Report shows', d.report], ['Plan', d.min_plan]];
  let state = '';
  if (d.installed) {
    state = '<p><strong>' + (d.activated ? 'On — this playbook is sending.' : 'Installed as a draft — nothing sends.') + '</strong>' +
      (d.placed_by_admin ? ' <span class="config-desc">Added by SwiftSoftware.</span>' : '') + '</p>';
    if (d.turned_on_blocker && !d.activated) state += '<p class="config-desc" role="alert" style="color:var(--warning,#b54708)">Before it can be turned on: ' + plbEsc(d.turned_on_blocker) + '</p>';
    if (d.activated) state += '<button type="button" class="btn btn-secondary btn-sm" onclick="plbTurnOff(' + JSON.stringify(d.code).replace(/"/g, '&quot;') + ')">Turn off (back to draft)</button> ';
    else state += '<button type="button" class="btn btn-primary btn-sm" onclick="plbTurnOn(' + JSON.stringify(d.code).replace(/"/g, '&quot;') + ')">Turn on</button> ';
    if (d.check_first && !d.check_confirmed) {
      state += '<div style="margin-top:8px"><label for="plbCheckWho" style="font-size:12px">Who checked this (a name)</label> ' +
        '<input id="plbCheckWho" type="text" value="' + escapeHtmlAttr(PLB_CHECK_WHO) + '" oninput="PLB_CHECK_WHO=this.value"> ' +
        '<button type="button" class="btn btn-secondary btn-sm" onclick="plbConfirmCheck(' + JSON.stringify(d.code).replace(/"/g, '&quot;') + ')">Confirm the Check first note</button></div>';
    }
    if (d.check_first && d.check_confirmed) state += '<p class="config-desc">Check first confirmed by ' + plbEsc(d.check_confirmed.confirmed_by) + '.</p>';
  } else {
    state = d.locked
      ? '<p class="config-desc" role="alert">' + plbEsc(d.locked_reason || 'This plan does not include it.') + '</p>'
      : plbIntoPicker() + '<button type="button" class="btn btn-primary btn-sm" onclick="plbInstall(' + JSON.stringify(d.code).replace(/"/g, '&quot;') + ')">Install as draft</button>';
  }
  return '<h3 style="margin-top:0">' + plbEsc(d.name) + '</h3>' +
    '<p class="config-desc">' + plbEsc(d.about) + '</p>' +
    '<dl class="config-desc">' + facts.map(function (f) {
      return '<div><dt style="display:inline;font-weight:600">' + plbEsc(f[0]) + ':</dt> <dd style="display:inline;margin:0">' + plbEsc(f[1]) + '</dd></div>';
    }).join('') + '</dl>' +
    (d.check_first ? '<p class="config-desc"><strong>Check first:</strong> ' + plbEsc(d.check_first) + '</p>' : '') +
    state +
    '<h4 style="margin-bottom:6px">Messages — with your answers filled in</h4>' +
    plbMessagesHtml(d);
}

function plbUpdatesHtml() {
  const u = PLB_UPDATES && PLB_UPDATES.updates;
  if (!u || !u.length) return '';
  return '<div class="panel" style="margin-bottom:12px"><h3 style="margin-top:0">Updates ready to accept</h3>' +
    u.map(function (x) {
      return '<div style="margin-bottom:8px"><strong>' + plbEsc(x.name) + '</strong> <span class="config-desc">version ' + x.installed_version + ' → ' + x.current_version + ' · ' + x.changes_count + ' message change(s)</span> ' +
        (x.tier_locked ? '<span class="config-desc">Locked on this plan.</span>' :
          '<button type="button" class="btn btn-secondary btn-sm" onclick="plbAcceptUpdate(' + JSON.stringify(x.playbook_code).replace(/"/g, '&quot;') + ')">Accept update (keeps your edits)</button>') + '</div>';
    }).join('') + '</div>';
}

function plbReportHtml() {
  if (!PLB_REPORT) return '';
  if (PLB_REPORT.error) {
    return '<div class="panel" style="margin-bottom:12px"><h3 style="margin-top:0">Your results</h3>' +
      '<p class="config-desc">' + plbEsc(PLB_REPORT.error) + '</p></div>';
  }
  const rows = PLB_REPORT.playbooks || [];
  if (!rows.length) return '';
  return '<div class="panel" style="margin-bottom:12px"><h3 style="margin-top:0">Your results</h3>' +
    '<p class="config-desc">Each installed playbook\u2019s own numbers: messages still due, finished and stopped.</p>' +
    rows.map(function (r) {
      return '<div>' + plbEsc(r.name) + ' \u2014 ' + (r.activated ? 'on' : 'draft') +
        ' \u00b7 ' + r.running + ' running, ' + r.finished + ' finished, ' + r.stopped + ' stopped</div>';
    }).join('') + '</div>';
}

function plbGatesHtml() {
  if (!PLB_GATES || !PLB_GATES.gates) return '';
  return '<div class="panel" style="margin-bottom:12px"><h3 style="margin-top:0">Release gates (admin)</h3>' +
    PLB_GATES.gates.map(function (g) {
      return '<div style="margin-bottom:6px"><strong>' + plbEsc(g.gate) + '</strong> — ' + plbEsc(g.description) + ' ' +
        (g.confirmed_at ? '<span class="config-desc">Confirmed by ' + plbEsc(g.confirmed_by) + '.</span>' :
          '<input id="plbGateWho" type="text" placeholder="Who confirmed it" value="' + escapeHtmlAttr(PLB_GATE_WHO) + '" oninput="PLB_GATE_WHO=this.value"> ' +
          '<button type="button" class="btn btn-secondary btn-sm" onclick="plbConfirmGate(' + JSON.stringify(g.gate).replace(/"/g, '&quot;') + ')">Record confirmation</button>') +
        '</div>';
    }).join('') + '</div>';
}

function plbRender() {
  const wrap = document.getElementById('plbWrap');
  if (!wrap || !PLB_DATA) return;
  const msg = PLB_MSG ? '<div role="status" aria-live="polite" style="margin-bottom:10px;color:' + (PLB_MSG_BAD ? 'var(--danger,#b42318)' : 'var(--success,#0f7b3e)') + '">' + plbEsc(PLB_MSG) + '</div>' : '';
  wrap.innerHTML = msg + plbAnswersPanel() + plbSendingPanel() + plbUpdatesHtml() + plbReportHtml() + plbGatesHtml() + plbCatRow() + plbFilterRow() +
    '<p class="config-desc" id="plbCount"></p>' + plbPackCards() +
    '<div style="display:flex;gap:16px;align-items:flex-start;flex-wrap:wrap">' +
      '<div id="plbList" style="flex:1 1 300px;min-width:260px"></div>' +
      '<div id="plbDetail" style="flex:2 1 420px;min-width:300px">' + plbDetailHtml() + '</div>' +
    '</div>';
  plbRenderList();
}

async function plbOpen(code) {
  PLB_CODE = code;
  PLB_CHECK_WHO = '';
  try {
    PLB_DETAIL = await API.get('/playbook-library/playbooks/' + encodeURIComponent(code));
    plbRender();
    const el = document.getElementById('plbDetail');
    if (el && el.scrollIntoView) el.scrollIntoView({ block: 'nearest' });
  } catch (e) { plbSay(e.message || 'That playbook could not be opened', true); plbRender(); }
}

function plbInstallBody() {
  return PLB_INTO ? { into: PLB_INTO } : {};
}

async function plbInstall(code) {
  try {
    const res = await API.post('/playbook-library/playbooks/' + encodeURIComponent(code) + '/install', plbInstallBody());
    if (res.already_installed) plbSay('Already installed — installing it again added nothing.', false);
    else plbSay('Installed as a draft: ' + (res.steps || 0) + ' message step(s), ' + (res.tasks || 0) + ' task(s), ' + (res.drafts || 0) + ' draft message(s). Nothing sends until you turn it on.', false);
    await plbLoad();
    await plbOpen(code);
  } catch (e) { plbSay(e.message || 'The playbook could not be installed', true); plbRender(); }
}

async function plbInstallPack(code) {
  try {
    const res = await API.post('/playbook-library/packs/' + encodeURIComponent(code) + '/install', plbInstallBody());
    plbSay(res.already_installed ? 'That pack is already installed — installing it again added nothing.' :
      'Installed ' + res.installed_count + ' playbook(s) as drafts' + (res.skipped_count ? ' (' + res.skipped_count + ' skipped)' : '') + '. Nothing sends until you turn one on.', false);
    await plbLoad();
  } catch (e) { plbSay(e.message || 'The pack could not be installed', true); plbRender(); }
}

async function plbTurnOn(code) {
  try {
    const res = await API.post('/playbook-library/playbooks/' + encodeURIComponent(code) + '/turn-on', {});
    plbSay('Turned on. ' + (res.note || ''), false);
    await plbLoad(); await plbOpen(code);
  } catch (e) { plbSay(e.message || 'It could not be turned on', true); plbRender(); }
}

async function plbTurnOff(code) {
  try {
    await API.post('/playbook-library/playbooks/' + encodeURIComponent(code) + '/turn-off', {});
    plbSay('Turned off — back to draft. Nothing sends.', false);
    await plbLoad(); await plbOpen(code);
  } catch (e) { plbSay(e.message || 'It could not be turned off', true); plbRender(); }
}

async function plbConfirmCheck(code) {
  try {
    await API.post('/playbook-library/playbooks/' + encodeURIComponent(code) + '/confirm-check', { who: PLB_CHECK_WHO || '' });
    plbSay('Check first confirmed.', false);
    await plbLoad(); await plbOpen(code);
  } catch (e) { plbSay(e.message || 'That confirmation was not accepted', true); plbRender(); }
}

async function plbAcceptUpdate(code) {
  try {
    const res = await API.post('/playbook-library/updates/' + encodeURIComponent(code) + '/accept', {});
    plbSay('Update accepted: ' + res.applied + ' message(s) updated' + (res.kept_edits ? ', ' + res.kept_edits + ' of your edits kept' : '') + '.', false);
    await plbLoad(); await plbOpen(code);
  } catch (e) { plbSay(e.message || 'The update was not accepted', true); plbRender(); }
}

async function plbConfirmGate(gate) {
  try {
    await API.post('/playbook-library/gates/' + encodeURIComponent(gate) + '/confirm', { who: PLB_GATE_WHO || '' });
    plbSay('Release gate confirmed.', false);
    await plbLoad();
  } catch (e) { plbSay(e.message || 'That confirmation was not accepted', true); plbRender(); }
}

TAB_RENDERERS['playbook-library'] = plbShell;
TAB_LOADERS['playbook-library'] = plbLoad;
