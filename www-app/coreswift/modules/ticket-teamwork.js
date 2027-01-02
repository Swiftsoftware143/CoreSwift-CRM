/* CoreSwift console module: ticket-teamwork (audit gaps 2.11 and 2.12)
 * Working on tickets together: who else has this conversation open and who is writing, parent and
 * child tickets, one-click scenarios, and the screen where an administrator says who is good at what.
 * tickets.js / messages.js / inbox-mail.js call csPresenceStart, csPresenceStop, csSendAnyway and
 * ticketTeamMount; everything else lives here.
 */

/* ── who else is here ─────────────────────────────────────────────────────────────────────── */
const CS_PRESENCE = { kind: null, id: null, box: null, el: null, timer: null, typedAt: 0, others: [] };

/* `boxId` is the reply box, `lineId` the line that says who is here. One conversation at a time. */
function csPresenceStart(kind, id, boxId, lineId) {
  csPresenceStop();
  CS_PRESENCE.kind = kind; CS_PRESENCE.id = id; CS_PRESENCE.box = boxId; CS_PRESENCE.el = lineId;
  const box = document.getElementById(boxId);
  if (box) box.addEventListener('input', function () {
    const first = Date.now() - CS_PRESENCE.typedAt > 4000;
    CS_PRESENCE.typedAt = Date.now();
    if (first) csPresenceBeat();
  });
  csPresenceBeat();
  CS_PRESENCE.timer = setInterval(csPresenceBeat, 5000);
}
function csPresenceStop() {
  if (CS_PRESENCE.timer) clearInterval(CS_PRESENCE.timer);
  if (CS_PRESENCE.id && STATE.token) API.del('/presence/' + CS_PRESENCE.kind + '/' + CS_PRESENCE.id).catch(function () {});
  CS_PRESENCE.timer = null; CS_PRESENCE.id = null; CS_PRESENCE.typedAt = 0; CS_PRESENCE.others = [];
}
async function csPresenceBeat() {
  const id = CS_PRESENCE.id;
  if (!id) return;
  // The window was closed some other way: the reply box is gone, so nobody is here.
  if (!document.getElementById(CS_PRESENCE.box)) { csPresenceStop(); return; }
  if (document.hidden) return;
  const box = document.getElementById(CS_PRESENCE.box);
  const typing = Date.now() - CS_PRESENCE.typedAt < 8000 && !!box.value.trim();
  try {
    const d = await API.post('/presence', { kind: CS_PRESENCE.kind, id: id, typing: typing });
    if (CS_PRESENCE.id !== id) return;
    CS_PRESENCE.others = (d && d.others) || [];
    csPresencePaint();
  } catch (e) { /* knowing who else is here is a help, never a reason to interrupt the work */ }
}
function csPresencePaint() {
  const el = document.getElementById(CS_PRESENCE.el);
  if (!el) return;
  const typing = CS_PRESENCE.others.filter(function (p) { return p.typing; }).map(function (p) { return p.name; });
  const here = CS_PRESENCE.others.filter(function (p) { return !p.typing; }).map(function (p) { return p.name; });
  const parts = [];
  if (typing.length) parts.push('<strong>' + escapeHtml(typing.join(' and ')) + '</strong> ' + (typing.length > 1 ? 'are' : 'is') + ' writing a reply');
  if (here.length) parts.push(escapeHtml(here.join(', ')) + ' ' + (here.length > 1 ? 'have' : 'has') + ' this open');
  const html = !parts.length ? '' :
    '<div style="margin:0 0 10px;padding:8px 12px;border-radius:8px;border:1px solid ' + (typing.length ? 'var(--warning)' : 'var(--border)') + ';font-size:13px">' + parts.join('. ') + '.</div>';
  if (el.innerHTML !== html) el.innerHTML = html;
}
/* The server refused because somebody is mid-reply. Ask, and answer true to send anyway. */
function csSendAnyway(e) {
  const m = (e && e.message) || '';
  return / writing (a reply|replies) right now/.test(m) ? confirmThen(m) : null;
}
window.addEventListener('pagehide', function () {
  if (!CS_PRESENCE.id || !STATE.token) return;
  try { fetch('/api/presence/' + CS_PRESENCE.kind + '/' + CS_PRESENCE.id, { method: 'DELETE', keepalive: true, headers: { Authorization: 'Bearer ' + STATE.token } }); } catch (e) {}
});

/* ── parent, children and scenarios on one ticket ─────────────────────────────────────────── */
const TK_DONE = ['solved', 'closed'];

function tkRelLine(t, extra) {
  return '<div style="display:flex;gap:8px;align-items:center;padding:6px 0;border-bottom:1px solid var(--border);flex-wrap:wrap">' +
    '<span style="font-size:12px;color:var(--text-muted)">CS-' + escapeHtml(String(t.number || '')) + '</span>' +
    '<a href="#" style="flex:1;min-width:140px;font-size:13px" onclick="event.preventDefault();openTicket(\'' + escapeHtmlAttr(String(t.id)) + '\')">' + escapeHtml(t.subject || '') + '</a>' +
    '<span class="badge ' + (TK_DONE.indexOf(t.status) >= 0 ? 'badge-success' : 'badge-warning') + '">' + escapeHtml(ticketStatusLabel(t.status)) + '</span>' + (extra || '') + '</div>';
}
function tkFamilyHtml(id, f) {
  f = f || {};
  const kids = f.children || [];
  let h = '';
  if (f.parent) {
    h += '<div style="font-size:12px;color:var(--text-muted)">Part of</div>' +
      tkRelLine(f.parent, '<button class="btn btn-ghost btn-xs" onclick="tkUnlink(\'' + id + '\')">Take out</button>');
  } else {
    if (kids.length) {
      h += '<div style="font-size:12px;color:var(--text-muted)">Child tickets: ' + (f.open_children || 0) + ' of ' + kids.length + ' still open</div>' +
        kids.map(function (k) { return tkRelLine(k); }).join('');
    }
    h += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px">' +
      '<button class="btn btn-secondary btn-sm" onclick="tkAddChild(\'' + id + '\')">Add a child ticket</button>' +
      (kids.length ? '' : '<button class="btn btn-ghost btn-sm" onclick="tkPutUnder(\'' + id + '\')">Put under a parent</button>') + '</div>';
  }
  return h;
}
/* Called by openTicket once its window is on screen. */
async function ticketTeamMount(id, data) {
  const el = document.getElementById('tkTeam');
  if (!el) return;
  csPresenceStart('ticket', id, 'tkReplyBox', 'tkPresence');
  el.innerHTML = card('Related tickets', tkFamilyHtml(id, data && data.family), '');
  try {
    const d = await API.get('/ticket-scenarios');
    const list = (d && d.scenarios) || [];
    const box = document.getElementById('tkScenarios');
    if (!box || !list.length) return;
    box.innerHTML = '<div style="font-size:12px;color:var(--text-muted);margin:10px 0 6px">Scenarios</div><div style="display:flex;gap:6px;flex-wrap:wrap">' +
      list.map(function (s) {
        return '<button class="btn btn-secondary btn-sm" title="' + escapeHtmlAttr(s.description || tkActsText(s.actions)) + '" onclick="tkRunScenario(\'' + id + '\',\'' + escapeHtmlAttr(s.id) + '\')">' + escapeHtml(s.name) + '</button>';
      }).join('') + '</div>';
  } catch (e) { /* no scenarios to show */ }
}
/* Ask what happens to open children, then run `go('close' | 'leave')`. */
let TK_CHILDREN_GO = null;
function tkChildrenAsk(e, go) {
  const m = (e && e.message) || '';
  if (!/open child tickets/.test(m)) return false;
  TK_CHILDREN_GO = go;
  showModal('This ticket still has open children', '<p>' + escapeHtml(m.split('. Close them')[0]) + '.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-secondary" onclick="TK_CHILDREN_GO(\'leave\')">Leave them open</button>' +
    '<button class="btn btn-primary" onclick="TK_CHILDREN_GO(\'close\')">Close them too</button>');
  return true;
}
async function tkRunScenario(id, sid, children) {
  try {
    const r = await API.post('/tickets/' + id + '/scenarios/' + sid, children ? { children: children } : {});
    const typed = ((document.getElementById('tkReplyBox') || {}).value || '').trim();
    await openTicket(id);
    const box = document.getElementById('tkReplyBox');
    if (box) box.value = [typed, (r && r.reply_text) || ''].filter(Boolean).join('\n\n');
    toast(r && r.reply_text ? 'Done. The reply is in the box: read it, then send.' : 'Done', 'success');
  } catch (e) {
    if (!children && tkChildrenAsk(e, function (c) { tkRunScenario(id, sid, c); })) return;
    toast('The scenario did not run: ' + ((e && e.message) || e), 'error');
  }
}
function tkAddChild(id) {
  showModal('Add a child ticket',
    '<p class="config-desc">Use this when one request needs work from two people. The child goes to whoever has the right skill.</p>' +
    '<div class="form-group"><label for="tkChildSubject">What needs doing</label><input type="text" id="tkChildSubject"></div>' +
    '<div class="form-group"><label for="tkChildBody">Details</label><textarea rows="3" id="tkChildBody"></textarea></div>' +
    '<div class="form-group"><label for="tkChildCat">Category (optional)</label><input type="text" id="tkChildCat" placeholder="billing"></div>',
    '<button class="btn btn-ghost" onclick="openTicket(\'' + id + '\')">Cancel</button><button class="btn btn-primary" onclick="tkAddChildSave(\'' + id + '\')">Add child ticket</button>');
  document.getElementById('tkChildSubject').focus();
}
async function tkAddChildSave(id) {
  const v = function (x) { return (document.getElementById(x).value || '').trim(); };
  if (!v('tkChildSubject')) { toast('Say what needs doing', 'error'); return; }
  try {
    await API.post('/tickets/' + id + '/children', { subject: v('tkChildSubject'), description: v('tkChildBody'), category: v('tkChildCat') || null });
    toast('Child ticket added', 'success');
    openTicket(id);
  } catch (e) { toast(e.message, 'error'); }
}
function tkPutUnder(id) {
  showModal('Put this ticket under a parent',
    '<div class="form-group"><label for="tkParentNo">Parent ticket number</label><input type="text" id="tkParentNo" inputmode="numeric" placeholder="1042"></div>',
    '<button class="btn btn-ghost" onclick="openTicket(\'' + id + '\')">Cancel</button><button class="btn btn-primary" onclick="tkPutUnderSave(\'' + id + '\')">Put under it</button>');
  document.getElementById('tkParentNo').focus();
}
async function tkPutUnderSave(id) {
  const no = (document.getElementById('tkParentNo').value || '').replace(/[^0-9]/g, '');
  if (!no) { toast('Type the parent ticket\'s number', 'error'); return; }
  try {
    const d = await API.get('/tickets?view=all&limit=100&q=' + no);
    const t = ((d && d.tickets) || []).find(function (x) { return String(x.number) === no; });
    if (!t) { toast('There is no ticket ' + no + ' here', 'error'); return; }
    await API.put('/tickets/' + id + '/parent', { parent_id: t.id });
    toast('Linked to CS-' + no, 'success');
    openTicket(id);
  } catch (e) { toast(e.message, 'error'); }
}
async function tkUnlink(id) {
  try { await API.put('/tickets/' + id + '/parent', { parent_id: null }); openTicket(id); }
  catch (e) { toast(e.message, 'error'); }
}

/* ── the set-up screen: routing and scenarios ─────────────────────────────────────────────── */
const TKR = { data: null, scenarios: [], canned: [], acts: [] };
const TK_ACTS = [
  ['set_status', 'Set the status'], ['set_priority', 'Set the priority'], ['assign', 'Assign to'], ['unassign', 'Unassign'],
  ['set_category', 'Set the category'], ['add_tag', 'Add a tag to the contact'], ['add_note', 'Add an internal note'], ['insert_reply', 'Put a saved answer in the reply box']
];
function tkActsText(list) {
  const name = Object.fromEntries(TK_ACTS);
  return (list || []).map(function (a) {
    const v = a.status ? ticketStatusLabel(a.status) : (a.priority || a.category || a.tag || '');
    return name[a.do] + (v ? ': ' + v : '');
  }).join(', ');
}
TAB_RENDERERS['ticket-routing'] = function () {
  return pageHeader('Ticket Routing', 'Who gets which ticket, and one-click actions for the ones you see every day',
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'tickets\')">Back to tickets</button>') + '<div id="tkRouting" style="display:grid;grid-template-columns:minmax(0,1fr);gap:14px"><div class="loading-wrap"><div class="spinner"></div></div></div>';
};
TAB_LOADERS['ticket-routing'] = async function () {
  const el = document.getElementById('tkRouting');
  if (!el) return;
  try {
    const r = await Promise.all([API.get('/ticket-routing'), API.get('/ticket-scenarios'), API.get('/helpdesk/canned').catch(function () { return {}; })]);
    TKR.data = r[0]; TKR.scenarios = r[1].scenarios || []; TKR.canned = r[2].replies || r[2].canned || (Array.isArray(r[2]) ? r[2] : []);
  } catch (e) { el.innerHTML = card('', '<p style="margin:0">' + escapeHtml(e.message) + '</p>'); return; }
  const d = TKR.data;
  const qname = function (id) { const q = d.queues.find(function (x) { return x.id === id; }); return q ? q.name : ''; };
  const cond = function (r) {
    return [['category', r.categories], ['language', r.languages], ['channel', r.channels], ['words', r.keywords]].filter(function (x) { return x[1].length; })
      .map(function (x) { return x[0] + ': ' + x[1].join(' or '); }).join(', ') || 'every ticket';
  };
  const row = 'display:flex;gap:10px;align-items:center;flex-wrap:wrap;padding:10px 0;border-bottom:1px solid var(--border)';
  el.innerHTML =
    card('How it works', '<label style="display:flex;gap:10px;align-items:center"><input type="checkbox" id="tkrOn" style="width:auto"' + (d.enabled ? ' checked' : '') + ' onchange="tkrSettings()"> Route new tickets by skill</label>' +
      '<p class="config-desc" style="margin:8px 0">A new ticket goes to the person with the right skill and the fewest open tickets. When nobody fits or everyone is full, it waits in the queue below and is tried again every minute.</p>' +
      '<div class="form-group" style="margin:0"><label for="tkrFallback">When nothing matches, wait in</label><select id="tkrFallback" onchange="tkrSettings()"><option value="">No queue, leave it unassigned</option>' +
        d.queues.map(function (q) { return '<option value="' + q.id + '"' + (q.id === d.fallback_queue_id ? ' selected' : '') + '>' + escapeHtml(q.name) + ' (' + q.waiting + ' waiting)</option>'; }).join('') +
      '</select></div>', '<button class="btn btn-ghost btn-sm" onclick="tkrAddQueue()">Add a queue</button>') +
    card('Your team', d.people.map(function (p) {
      return '<div style="' + row + '"><div style="flex:1;min-width:180px"><strong>' + escapeHtml(p.name) + '</strong><div class="config-desc">' +
        (p.takes_tickets ? (p.skills.length ? escapeHtml(p.skills.join(', ')) : 'No skills yet') : 'Not taking tickets') + '. ' + p.open_now + ' open' + (p.max_open ? ' of ' + p.max_open : '') + '</div></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="tkrPerson(\'' + p.user_id + '\')">Edit</button></div>';
    }).join('')) +
    card('Rules, first match wins', (d.rules.length ? d.rules.map(function (r) {
      return '<div style="' + row + '"><div style="flex:1;min-width:180px"><strong>' + escapeHtml(r.name) + '</strong>' + (r.is_active ? '' : ' <span class="badge badge-muted">off</span>') +
        '<div class="config-desc">' + escapeHtml(cond(r)) + ' → ' + escapeHtml(r.skill) + (r.queue_id ? ', else ' + escapeHtml(qname(r.queue_id)) : '') + '</div></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="tkrRule(\'' + r.id + '\')">Edit</button></div>';
    }).join('') : '<p class="config-desc" style="margin:0">No rules yet, so tickets are not routed. Give someone a skill, then add a rule.</p>'), '<button class="btn btn-primary btn-sm" onclick="tkrRule()">Add a rule</button>') +
    card('Scenarios', (TKR.scenarios.length ? TKR.scenarios.map(function (s) {
      return '<div style="' + row + '"><div style="flex:1;min-width:180px"><strong>' + escapeHtml(s.name) + '</strong><div class="config-desc">' + escapeHtml(tkActsText(s.actions)) + '</div></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="tkrScenario(\'' + s.id + '\')">Edit</button></div>';
    }).join('') : '<p class="config-desc" style="margin:0">A scenario does several things to a ticket with one press, such as set it to waiting, tag the contact and prepare the reply. It never sends the reply for you.</p>'),
      '<button class="btn btn-primary btn-sm" onclick="tkrScenario()">Add a scenario</button>');
};
function tkrReload() { closeModal(); TAB_LOADERS['ticket-routing'](); }
async function tkrTry(fn, ok) { try { const r = await fn(); toast((r && r.warning) || ok, r && r.warning ? 'warning' : 'success'); tkrReload(); } catch (e) { toast(e.message, 'error'); } }
function tkrSettings() {
  tkrTry(function () { return API.put('/ticket-routing', { enabled: document.getElementById('tkrOn').checked, fallback_queue_id: document.getElementById('tkrFallback').value || null }); }, 'Saved');
}
function tkrAddQueue() {
  showModal('Add a queue', '<div class="form-group"><label for="tkrQName">Name</label><input type="text" id="tkrQName" placeholder="Billing"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="tkrSaveQueue()">Add queue</button>');
}
// Its own function so the path is a plain quoted literal (the old escaped-quote inline handler hid
// the call site from the ui-coverage watch).
function tkrSaveQueue() {
  tkrTry(function () { return API.post('/ticket-routing/queues', { name: document.getElementById('tkrQName').value }); }, 'Queue added');
}
function tkrList(id) { return (document.getElementById(id).value || '').split(',').map(function (x) { return x.trim(); }).filter(Boolean); }
function tkrPerson(id) {
  const p = TKR.data.people.find(function (x) { return x.user_id === id; });
  showModal(escapeHtml(p.name),
    '<div class="form-group"><label for="tkrSkills">Skills, separated by commas</label><input type="text" id="tkrSkills" value="' + escapeHtmlAttr(p.skills.join(', ')) + '" placeholder="billing, spanish"></div>' +
    '<div class="form-group"><label for="tkrMax">Most open tickets at once (blank for no limit)</label><input type="number" min="1" id="tkrMax" value="' + (p.max_open || '') + '"></div>' +
    '<label style="display:flex;gap:10px;align-items:center"><input type="checkbox" id="tkrTakes" style="width:auto"' + (p.takes_tickets ? ' checked' : '') + '> Taking tickets</label>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="tkrPersonSave(\'' + id + '\')">Save</button>');
}
function tkrPersonSave(id) {
  tkrTry(function () { return API.put('/ticket-routing/people/' + id, { skills: tkrList('tkrSkills'), takes_tickets: document.getElementById('tkrTakes').checked, max_open: parseInt(document.getElementById('tkrMax').value, 10) || null }); }, 'Saved');
}
function tkrRule(id) {
  const r = TKR.data.rules.find(function (x) { return x.id === id; }) || { name: '', categories: [], languages: [], channels: [], keywords: [], skill: '', is_active: true };
  const f = function (fid, label, val, ph) { return '<div class="form-group"><label for="' + fid + '">' + label + '</label><input type="text" id="' + fid + '" value="' + escapeHtmlAttr(val) + '" placeholder="' + ph + '"></div>'; };
  const skills = Array.from(new Set([].concat.apply([], TKR.data.people.map(function (p) { return p.skills; })))).sort();
  showModal(id ? 'Edit rule' : 'Add a rule',
    f('tkrRName', 'Name', r.name, 'Billing questions') +
    '<p class="config-desc">Fill in at least one. A ticket has to match every line you fill in. Separate choices with commas.</p>' +
    f('tkrRCat', 'Category', r.categories.join(', '), 'billing') + f('tkrRLang', 'Language', r.languages.join(', '), 'es') +
    f('tkrRChan', 'Channel (' + TKR.data.channels.join(', ') + ')', r.channels.join(', '), 'email') + f('tkrRWords', 'Words in the subject or message', r.keywords.join(', '), 'invoice, refund') +
    '<div class="form-group"><label for="tkrRSkill">Give it to someone with this skill</label><input type="text" id="tkrRSkill" list="tkrSkillList" value="' + escapeHtmlAttr(r.skill) + '" placeholder="billing"><datalist id="tkrSkillList">' +
      skills.map(function (x) { return '<option value="' + escapeHtmlAttr(x) + '">'; }).join('') + '</datalist></div>' +
    '<div class="form-group"><label for="tkrRQueue">If nobody is free, wait in</label><select id="tkrRQueue"><option value="">The fallback queue</option>' +
      TKR.data.queues.map(function (q) { return '<option value="' + q.id + '"' + (q.id === r.queue_id ? ' selected' : '') + '>' + escapeHtml(q.name) + '</option>'; }).join('') + '</select></div>' +
    '<label style="display:flex;gap:10px;align-items:center"><input type="checkbox" id="tkrROn" style="width:auto"' + (r.is_active ? ' checked' : '') + '> On</label>',
    (id ? '<button class="btn btn-ghost" style="color:var(--error);margin-right:auto" onclick="tkrTry(function(){return API.del(\'/ticket-routing/rules/' + id + '\')},\'Rule deleted\')">Delete</button>' : '') +
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="tkrRuleSave(\'' + (id || '') + '\')">Save rule</button>');
}
function tkrRuleSave(id) {
  const v = function (x) { return document.getElementById(x).value; };
  const b = { name: v('tkrRName'), categories: tkrList('tkrRCat'), languages: tkrList('tkrRLang'), channels: tkrList('tkrRChan'), keywords: tkrList('tkrRWords'), skill: v('tkrRSkill'), queue_id: v('tkrRQueue') || null, is_active: document.getElementById('tkrROn').checked };
  tkrTry(function () { return id ? API.put('/ticket-routing/rules/' + id, b) : API.post('/ticket-routing/rules', b); }, 'Rule saved');
}
/* A scenario is a list of actions; TKR.acts is the one being edited. */
function tkrScenario(id) {
  const s = TKR.scenarios.find(function (x) { return x.id === id; }) || { name: '', description: '', actions: [{ do: 'set_status', status: 'pending' }] };
  TKR.acts = JSON.parse(JSON.stringify(s.actions));
  showModal(id ? 'Edit scenario' : 'Add a scenario',
    '<div class="form-group"><label for="tkrSName">Button name</label><input type="text" id="tkrSName" value="' + escapeHtmlAttr(s.name) + '" placeholder="Refund approved"></div><div id="tkrActs"></div>' +
    '<button class="btn btn-secondary btn-sm" onclick="TKR.acts.push({do:\'add_note\',text:\'\'});tkrActsPaint()">Add an action</button>',
    (id ? '<button class="btn btn-ghost" style="color:var(--error);margin-right:auto" onclick="tkrTry(function(){return API.del(\'/ticket-scenarios/' + id + '\')},\'Scenario deleted\')">Delete</button>' : '') +
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="tkrScenarioSave(\'' + (id || '') + '\')">Save scenario</button>', true);
  tkrActsPaint();
}
function tkrActsPaint() {
  const pick = function (i, key, list, cur) {
    return '<select aria-label="Value" style="flex:1;min-width:150px" onchange="TKR.acts[' + i + '].' + key + '=this.value||null">' + list.map(function (o) {
      return '<option value="' + escapeHtmlAttr(o[0]) + '"' + (String(o[0]) === String(cur || '') ? ' selected' : '') + '>' + escapeHtml(o[1]) + '</option>'; }).join('') + '</select>';
  };
  const text = function (i, key, cur, ph) { return '<input type="text" aria-label="Value" style="flex:1;min-width:150px" value="' + escapeHtmlAttr(cur || '') + '" placeholder="' + ph + '" oninput="TKR.acts[' + i + '].' + key + '=this.value">'; };
  document.getElementById('tkrActs').innerHTML = TKR.acts.map(function (a, i) {
    let v = '';
    if (a.do === 'set_status') v = pick(i, 'status', TICKET_STATUSES.map(function (s) { return [s, ticketStatusLabel(s)]; }), a.status);
    if (a.do === 'set_priority') v = pick(i, 'priority', [['low', 'Low'], ['medium', 'Normal'], ['high', 'High'], ['urgent', 'Urgent']], a.priority);
    if (a.do === 'assign') v = pick(i, 'user_id', [['', 'Whoever presses the button']].concat(TKR.data.people.map(function (p) { return [p.user_id, p.name]; })), a.user_id);
    if (a.do === 'set_category') v = text(i, 'category', a.category, 'billing');
    if (a.do === 'add_tag') v = text(i, 'tag', a.tag, 'refunded');
    if (a.do === 'add_note') v = text(i, 'text', a.text, 'Only your team sees this');
    if (a.do === 'insert_reply') v = TKR.canned.length ? pick(i, 'canned_id', TKR.canned.map(function (c) { return [c.id, c.title]; }), a.canned_id) : '<span class="config-desc" style="flex:1">Save an answer in Knowledge first.</span>';
    return '<div class="form-group" style="display:flex;flex-direction:row;gap:8px;align-items:center;margin-bottom:12px;flex-wrap:wrap"><select aria-label="Action" style="flex:1;min-width:170px" onchange="tkrActKind(' + i + ',this.value)">' +
      TK_ACTS.map(function (k) { return '<option value="' + k[0] + '"' + (k[0] === a.do ? ' selected' : '') + '>' + k[1] + '</option>'; }).join('') + '</select>' + v +
      '<button class="btn btn-ghost btn-sm" aria-label="Remove this action" onclick="TKR.acts.splice(' + i + ',1);tkrActsPaint()">✕</button></div>';
  }).join('');
}
function tkrActKind(i, kind) {
  const start = { set_status: { status: 'pending' }, set_priority: { priority: 'high' }, assign: { user_id: null }, set_category: { category: '' }, add_tag: { tag: '' }, add_note: { text: '' }, insert_reply: { canned_id: (TKR.canned[0] || {}).id } };
  TKR.acts[i] = Object.assign({ do: kind }, start[kind] || {});
  tkrActsPaint();
}
function tkrScenarioSave(id) {
  const b = { name: document.getElementById('tkrSName').value, actions: TKR.acts };
  tkrTry(function () { return id ? API.put('/ticket-scenarios/' + id, b) : API.post('/ticket-scenarios', b); }, 'Scenario saved');
}
