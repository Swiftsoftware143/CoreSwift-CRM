/* CoreSwift console module: lists
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- LISTS
function listsShell() {
  return pageHeader('Lists', 'Contact lists for segmentation',
    '<button class="btn btn-primary btn-sm" onclick="lsNewList()">+ New List</button>') +
  // NEWSLETTER SUBSCRIBERS (kanban t_b6748c6a): the per-city public subscribe lists, their live
  // member counts and the public address each publication's signup form uses. Reads
  // GET /api/lists/subscribers (newsletter_public_lists joined to lists.member_count).
  '<div id="lsNewsletter" style="margin-bottom:16px"></div>' +
  '<div id="listsTable"><div class="loading-wrap"><div class="spinner"></div> Loading lists...</div></div>' +
  '<div id="lsDetail" style="margin-top:16px"></div>';
}
async function lsLoadNewsletter() {
  const box = document.getElementById('lsNewsletter');
  if (!box) return;
  try {
    const subs = famList(await API.get('/lists/subscribers'), 'subscriptions');
    if (!subs.length) { box.innerHTML = ''; return; }
    const rows = subs.map(function (s) {
      const url = s.subscribe_url || '';
      return [
        fh(s.publication || ''),
        fh(s.city || ''),
        s.subscribers !== null && s.subscribers !== undefined ? s.subscribers : 0,
        '<a href="' + escapeHtml(url) + '" target="_blank" rel="noopener">' + fh(url) + '</a>',
      ];
    });
    box.innerHTML = '<h3 style="margin:0 0 8px;font-size:15px">Newsletter subscribers</h3>' +
      '<p style="margin:0 0 8px;color:var(--text-secondary);font-size:13px">Each city list has its own public subscribe page. Counts below are the live members of the list it feeds.</p>' +
      dataTable(['Publication', 'City', 'Subscribers', 'Public subscribe page'], rows,
        'No newsletter lists are mapped for this workspace.');
  } catch (e) { /* the lists table carries the error */ box.innerHTML = ''; }
}
async function loadListsTab() {
  lsLoadNewsletter();
  const el = document.getElementById('listsTable');
  if (!el) return;
  try {
    const lists = famList(await API.get('/lists'), 'lists');
    const rows = lists.map(function (l) {
      const dyn = l.list_type === 'dynamic';
      // THE LIST'S OWN SENDER (kanban t_198daf74): what a broadcast to this list sends as when the
      // request names nothing. Blank = the workspace identity.
      const sender = l.from_address || l.from_name
        ? ((l.from_name ? fh(l.from_name) + ' ' : '') + (l.from_address ? '&lt;' + fh(l.from_address) + '&gt;' : '')).trim()
        : '<span class="badge badge-muted">Workspace sender</span>';
      return [
        fh(l.name),
        l.member_count !== null && l.member_count !== undefined ? l.member_count : '—',
        '<span class="badge ' + (dyn ? 'badge-primary' : 'badge-muted') + '">' + fh(l.list_type) + '</span>',
        sender,
        l.created_at ? new Date(l.created_at).toLocaleDateString() : '—',
        '<button class="btn btn-secondary btn-xs" onclick="lsMembers(\'' + l.id + '\')">Members</button>' +
        '<button class="btn btn-secondary btn-xs" onclick="lsSender(\'' + l.id + '\')">Sender</button>' +
        // EVERY list has a welcome automation (David, 2026-12-11). The button is on every row,
        // static or dynamic, because the automation belongs to the list, not to how membership is
        // decided.
        '<button class="btn btn-secondary btn-xs" onclick="lsWelcome(\'' + l.id + '\')">Welcome</button>' +
        (dyn ? '<button class="btn btn-secondary btn-xs" onclick="lsRules(\'' + l.id + '\')">Rules</button>' +
               '<button class="btn btn-primary btn-xs" onclick="lsEvaluate(\'' + l.id + '\')">Evaluate</button>' : '')
      ];
    });
    el.innerHTML = dataTable(['Name', 'Members', 'Type', 'Sender', 'Created', 'Actions'], rows,
      'No lists yet. Create a list to segment your contacts.');
  } catch (e) { famErr(el, 'Lists', e); }
}
/* A DYNAMIC LIST'S RULES, EDITABLE (2026-11-25).
 *
 * The engine has been live for weeks — membership is recomputed from rules and refreshed at the writers —
 * but nothing in this console could WRITE a rule, so "dynamic" was a label an operator could pick and then
 * never configure. This is that missing half: the same vocabulary the evaluator implements, no invented
 * options, so a rule the user saves is a rule the engine can actually run.
 *
 * Vocabulary comes from src/lists/evaluator.rs: tag · score · deal_source · deal_stage · deal_date.
 * An unknown field is silently ignored by the engine, which would show as "no rules matched" — so the
 * dropdowns are built from that list and nothing else.
 */
var LS_FIELDS = [
  { id: 'tag',         label: 'Contact has a tag',           ops: ['equals'], values: 'tag' },
  { id: 'score',       label: 'Lead score',                  ops: ['gte', 'lte', 'equals'], values: 'number' },
  { id: 'deal_source', label: 'Deal came from a source',     ops: ['equals'], values: 'text' },
  { id: 'deal_stage',  label: 'Deal is in a stage',          ops: ['equals', 'in'], values: 'text' },
  { id: 'deal_date',   label: 'Deal date is in a window',    ops: ['equals'], values: 'window' },
  // The contact's OWN fields — "everyone in Palm Bay", "job title Owner". The columns are the ones the
  // evaluator implements; anything else is refused by the server with the list of valid ones.
  { id: 'contact_field', label: 'A contact field',            ops: ['equals', 'contains'], values: 'contact' },
  // WHAT THE CONTACT DID, not what somebody remembered to tag (kanban t_d88caea0). Every one of these
  // reads evidence the product already records — provider opens/clicks, inbound mail, confirmed
  // bookings — and the membership maintains itself at those writers, so the answer to "who opened my
  // email in the last 30 days?" is a list, not a manual audit.
  { id: 'email_opened',     label: 'Opened an email',          ops: ['within_days'], values: 'days' },
  { id: 'link_clicked',     label: 'Clicked a link in an email', ops: ['within_days'], values: 'days' },
  { id: 'email_replied',    label: 'Replied to an email',      ops: ['within_days'], values: 'days' },
  { id: 'booking_attended', label: 'Attended a booking',       ops: ['within_days'], values: 'days' },
  { id: 'last_activity',    label: 'Last activity',            ops: ['within_days', 'not_within_days'], values: 'days' }
];
var LS_COLUMNS = ['city', 'state', 'country', 'job_title', 'title', 'company', 'source', 'score_category', 'gender'];
var LS_WINDOWS = [
  { id: 'today', label: 'today' },
  { id: 'this_week', label: 'this week' },
  { id: 'this_month', label: 'this month' },
  { id: 'later', label: 'today or later' }
];
var LS_RULES = [];
var LS_LIST_ID = null;

// Whether the rules on screen are the ones the SERVER sent. Save rules posts LS_RULES, so with a
// failed read that array is empty and saving would overwrite real rules with nothing — the read
// failure must therefore block the save, not just show a toast (2026-11-29).
var LS_LOADED = false;
async function lsRules(listId) {
  LS_LIST_ID = listId;
  LS_RULES = [];
  LS_LOADED = false;
  lsRulesModal();
  try {
    const l = await API.get('/lists/' + listId);
    var titleEl = document.getElementById('lsRulesTitle');
    if (titleEl) titleEl.textContent = (l.name || 'List') + ' — membership rules';
    LS_RULES = (l.rules || []).map(function (r) {
      return { field: r.field, operator: r.operator, value: r.value };
    });
    LS_LOADED = true;
    lsPaintRules();
  } catch (e) { toast('Could not read the rules: ' + e.message, 'error'); }
}

function lsPaintRules() {
  var body = document.getElementById('lsRulesBody');
  if (!body) return;
  if (!LS_RULES.length) {
    body.innerHTML = '<p style="color:var(--text-secondary);font-size:13px;margin:0">No rules yet — a dynamic list with no rules has no members. Add the first rule below.</p>';
    return;
  }
  body.innerHTML = LS_RULES.map(function (r, i) {
    var spec = LS_FIELDS.filter(function (f) { return f.id === r.field; })[0] || LS_FIELDS[0];
    var val = (r.value === null || r.value === undefined) ? '' : (typeof r.value === 'object' ? (r.value[0] || '') : r.value);
    var valueInput;
    if (spec.values === 'contact') {
      var obj = (r.value && typeof r.value === 'object') ? r.value : {};
      valueInput = '<select onchange="lsSetContact(' + i + ',\'column\',this.value)" style="min-width:130px">' +
        LS_COLUMNS.map(function (c) {
          return '<option value="' + c + '"' + ((obj.column || 'city') === c ? ' selected' : '') + '>' + c.replace('_', ' ') + '</option>';
        }).join('') +
      '</select>' +
      '<input type="text" value="' + fh(obj.equals || '') + '" placeholder="value" onchange="lsSetContact(' + i + ',\'equals\',this.value)" style="min-width:140px">';
    } else if (spec.values === 'window') {
      valueInput = '<select onchange="lsSetRule(' + i + ',\'value\',this.value)" style="min-width:130px">' +
        LS_WINDOWS.map(function (w) {
          return '<option value="' + w.id + '"' + (String(val) === w.id ? ' selected' : '') + '>' + w.label + '</option>';
        }).join('') + '</select>';
    } else if (spec.values === 'days') {
      // A behaviour rule's value is a WINDOW IN DAYS. min=1 is not decoration: "within 0 days" can
      // never match anybody and would look exactly like a list nobody qualifies for.
      valueInput = '<input type="number" min="1" max="3650" step="1" value="' + fh(val || 30) + '" ' +
        'onchange="lsSetRule(' + i + ',\'value\',parseInt(this.value,10))" style="width:90px">' +
        '<span style="font-size:12px;color:var(--text-secondary)">days</span>';
    } else if (spec.values === 'number') {
      valueInput = '<input type="number" value="' + fh(val) + '" onchange="lsSetRule(' + i + ',\'value\',parseFloat(this.value))" style="width:110px">';
    } else {
      valueInput = '<input type="text" value="' + fh(val) + '" placeholder="' + (spec.values === 'tag' ? 'tag name' : 'exact value') + '" onchange="lsSetRule(' + i + ',\'value\',this.value)" style="min-width:160px">';
    }
    return '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;padding:6px 0;border-top:1px solid rgba(128,128,128,.18)">' +
      '<select onchange="lsSetRule(' + i + ',\'field\',this.value)" style="min-width:200px">' +
        LS_FIELDS.map(function (f) {
          return '<option value="' + f.id + '"' + (f.id === r.field ? ' selected' : '') + '>' + f.label + '</option>';
        }).join('') +
      '</select>' +
      '<select onchange="lsSetRule(' + i + ',\'operator\',this.value)">' +
        spec.ops.map(function (o) {
          return '<option value="' + o + '"' + (o === r.operator ? ' selected' : '') + '>' + (o === 'gte' ? 'at least' : o === 'lte' ? 'at most' : o === 'within_days' ? 'in the last' : o === 'not_within_days' ? 'not in the last' : o) + '</option>';
        }).join('') +
      '</select>' +
      valueInput +
      '<button class="btn btn-ghost btn-xs" onclick="lsDropRule(' + i + ')">Remove</button>' +
    '</div>';
  }).join('');
}

function lsSetRule(i, key, val) {
  if (!LS_RULES[i]) return;
  LS_RULES[i][key] = val;
  if (key === 'field') {
    var spec = LS_FIELDS.filter(function (f) { return f.id === val; })[0];
    LS_RULES[i].operator = spec.ops[0];
    // A behaviour rule needs a WINDOW; default it to 30 days so the row is complete the moment the
    // field is picked (an empty value is refused on save, and 30 is the window the guides use).
    LS_RULES[i].value = spec.values === 'days' ? 30 : '';
  }
  lsPaintRules();
}

// A contact-field rule carries an object, not a scalar: {column, equals}. Keeping the shape here means the
// console sends exactly what the evaluator reads.
function lsSetContact(i, key, val) {
  if (!LS_RULES[i]) return;
  var cur = (LS_RULES[i].value && typeof LS_RULES[i].value === 'object') ? LS_RULES[i].value : {};
  cur[key] = val;
  if (!cur.column) cur.column = 'city';
  LS_RULES[i].value = cur;
  lsPaintRules();
}

function lsAddRule() {
  LS_RULES.push({ field: 'tag', operator: 'equals', value: '' });
  lsPaintRules();
}

function lsDropRule(i) {
  LS_RULES.splice(i, 1);
  lsPaintRules();
}

async function lsSaveRules() {
  // Nothing was read, so nothing may be written: an empty array here is not "no rules", it is a
  // read that failed, and posting it would wipe the list's real rules.
  if (!LS_LOADED) { toast('The rules could not be read, so nothing was saved. Close this and open the list again.', 'error'); return; }
  var bad = LS_RULES.filter(function (r) {
    if (r.field === 'contact_field') {
      var o = (r.value && typeof r.value === 'object') ? r.value : {};
      return !o.equals || String(o.equals).trim() === '';
    }
    var spec = LS_FIELDS.filter(function (f) { return f.id === r.field; })[0] || {};
    if (spec.values === 'days') {
      var d = parseInt(r.value, 10);
      return !(d >= 1 && d <= 3650);
    }
    return r.value === '' || r.value === null || r.value === undefined;
  });
  if (bad.length) { toast('Every rule needs a value — ' + bad.length + ' is missing one (a time window is a number of days, 1 or more).', 'error'); return; }
  try {
    await API.patch('/lists/' + LS_LIST_ID, { rules: LS_RULES });
    var res = await API.post('/lists/' + LS_LIST_ID + '/evaluate', {});
    LS_RULES = LS_RULES;
    toast('Saved. ' + (res.total_matched !== undefined ? res.total_matched + ' contact(s) match, ' + res.added + ' added, ' + res.removed + ' removed.' : 'Rules saved.'), 'success');
    loadListsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

async function lsEvaluateNow() {
  try {
    var res = await API.post('/lists/' + LS_LIST_ID + '/evaluate', {});
    toast('Evaluated: ' + (res.total_matched || 0) + ' match, ' + (res.added || 0) + ' added, ' + (res.removed || 0) + ' removed.', 'success');
    loadListsTab();
  } catch (e) { toast('Evaluate failed: ' + e.message, 'error'); }
}

// The list's own sender default (kanban t_198daf74). Empty both = the workspace identity; the
// address must sit on a domain this workspace has verified, and the server says so in the toast.
async function lsSender(listId) {
  let l = {};
  try { l = await API.get('/lists/' + listId); } catch (e) { l = {}; }
  showModal('Sender for this list',
    '<p class="config-desc" style="margin:0 0 10px">What a broadcast to this list sends as when the ' +
      'broadcast screen leaves the sender empty. Leave both blank to use the workspace identity.</p>' +
    '<div class="form-group"><label>From name</label>' +
      '<input type="text" id="lsFromName" placeholder="David Giraudy, Publisher, Boca Luxe Ledger" value="' +
      escapeHtml(l.from_name || '') + '"></div>' +
    '<div class="form-group"><label>From address</label>' +
      '<input type="text" id="lsFromAddr" placeholder="david@yourdomain.com" value="' +
      escapeHtml(l.from_address || '') + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="lsSaveSender(\'' + listId + '\')">Save sender</button>');
}
async function lsSaveSender(listId) {
  const name = ((document.getElementById('lsFromName') || {}).value || '').trim();
  const addr = ((document.getElementById('lsFromAddr') || {}).value || '').trim();
  try {
    await API.patch('/lists/' + listId, { from_address: addr, from_name: name });
    closeModal();
    toast((addr || name) ? 'List sender saved' : 'This list uses the workspace sender', 'success');
    loadListsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

function lsNewList() {
  showModal('New List',
    '<div class="form-group"><label>Name</label><input type="text" id="lsName"></div>' +
    '<div class="form-group"><label>Description</label><textarea id="lsDesc" rows="2"></textarea></div>' +
    '<div class="form-group"><label>Type</label><select id="lsType">' +
      '<option value="static">static — members added by hand</option>' +
      '<option value="dynamic">dynamic — membership evaluated from rules</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="lsCreateList()">Create</button>');
}
async function lsCreateList() {
  const name = (document.getElementById('lsName').value || '').trim();
  if (!name) { toast('List name is required', 'error'); return; }
  try {
    await API.post('/lists', {
      name: name,
      description: (document.getElementById('lsDesc').value || '').trim() || null,
      list_type: document.getElementById('lsType').value
    });
    closeModal(); toast('List created', 'success'); loadListsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
async function lsMembers(listId) {
  const el = document.getElementById('lsDetail');
  if (!el) return;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading members...</div>';
  try {
    const members = famList(await API.get('/lists/' + listId + '/members'), 'members');
    el.innerHTML = card('List members (' + members.length + ')',
      dataTable(['Contact', 'Added', 'Manually', 'SMS', 'Actions'],
        members.map(function (m) {
          // WHY a welcome text did or did not go: a number alone is not consent.
          var sms;
          if (m.sms_state === 'consent') sms = 'consent on record';
          else if (m.sms_state === 'no_consent') sms = 'SMS: no consent';
          else sms = 'no number';
          if (m.sms_scheduled_for) {
            sms += ' · ' + (m.sms_deferred_for_quiet_hours ? 'text waits for ' : 'text due ') +
              new Date(m.sms_scheduled_for).toLocaleString();
          }
          return [
            fh(m.name || m.email || m.contact_id),
            m.added_at ? new Date(m.added_at).toLocaleDateString() : '—',
            m.added_manually ? 'yes' : 'no',
            fh(sms),
            '<button class="btn btn-ghost btn-xs" onclick="lsRemoveMember(\'' + listId + '\',\'' +
              (m.contact_id || m.id) + '\')">Remove</button>'
          ];
        }), 'This list has no members yet.'), '');
  } catch (e) { famErr(el, 'List members', e); }
}
function lsRemoveMember(listId, contactId) {
  confirmThen('Remove this person from the list? The contact stays in your CRM.', function () {
    API.del('/lists/' + listId + '/members/' + contactId)
      .then(function () { toast('Member removed', 'success'); lsMembers(listId); loadListsTab(); })
      .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
  });
}
function lsEvaluate(listId) {
  API.post('/lists/' + listId + '/evaluate', {})
    .then(function (r) {
      toast('Evaluated: ' + JSON.stringify(r).slice(0, 120), 'success');
      lsMembers(listId); loadListsTab();
    })
    .catch(function (e) { toast('Evaluate failed: ' + e.message, 'error'); });
}
TAB_RENDERERS['lists'] = listsShell;
TAB_LOADERS['lists'] = loadListsTab;
// ---------------------------------------------------------------- WELCOME AUTOMATION
// David, 2026-12-11: "In each list you should have an automation set up - welcome email is always
// going to be 60 seconds after the person gets on the list. Even with the affiliate list I can
// always go in and change things."
//
// ONE list at a time. The dialog is bound to LS_WELCOME_ID, the read comes from the server (so a
// second tab's edit is what you see), and Save writes only THIS list's channel.
var LS_WELCOME = null;
var LS_WELCOME_ID = null;
var LS_TEMPLATES = [];

function lsWaitLabel(secs) {
  if (secs === 0) return 'as soon as they join';
  if (secs === 60) return '60 seconds after joining';
  if (secs === 3600) return '1 hour after joining';
  if (secs === 86400) return '1 day after joining';
  return secs + ' seconds after joining';
}

async function lsWelcome(listId) {
  LS_WELCOME_ID = listId;
  LS_WELCOME = null;
  showModal('Welcome automation',
    '<div class="loading-wrap"><div class="spinner"></div> Loading the automation...</div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary" onclick="lsSaveWelcome()">Save</button>');
  try {
    var pack = await Promise.all([
      API.get('/lists/' + listId + '/welcome'),
      API.get('/comms/templates?per_page=100').catch(function () { return { templates: [] }; })
    ]);
    LS_WELCOME = pack[0];
    LS_TEMPLATES = famList(pack[1], 'templates');
    lsPaintWelcome();
  } catch (e) {
    var body = document.getElementById('modalBody');
    if (body) body.innerHTML = '<p style="color:var(--danger,#c0392b)">Could not read this list\'s welcome automation: ' + fh(e.message) + '</p>';
  }
}

function lsTemplateOptions(currentId, channel) {
  var list = LS_TEMPLATES.filter(function (t) { return (t.channel || 'email') === channel; });
  var html = list.map(function (t) {
    return '<option value="' + t.id + '"' + (t.id === currentId ? ' selected' : '') + '>' + fh(t.name) + '</option>';
  }).join('');
  if (currentId && !list.some(function (t) { return t.id === currentId; })) {
    html = '<option value="' + currentId + '" selected>This list\'s own template</option>' + html;
  }
  return html;
}

function lsChannelPanel(key, label, channel, state, extra) {
  if (!state) {
    return '<div style="padding:10px 0;border-top:1px solid rgba(128,128,128,.18)">' +
      '<strong>' + label + '</strong><p style="font-size:13px;color:var(--text-secondary)">' +
      'This list has no ' + label.toLowerCase() + ' channel yet.</p></div>';
  }
  var waits = (LS_WELCOME.waits || []).map(function (w) {
    return '<option value="' + w.seconds + '"' + (Number(state.delay_seconds) === Number(w.seconds) ? ' selected' : '') + '>' + fh(w.label) + '</option>';
  }).join('');
  return '<div style="padding:10px 0;border-top:1px solid rgba(128,128,128,.18)">' +
    '<label style="display:flex;gap:8px;align-items:center;font-weight:600">' +
      '<input type="checkbox" id="lsOn_' + key + '"' + (state.on ? ' checked' : '') + '> ' + label +
      ' — <span id="lsWhen_' + key + '">' + lsWaitLabel(Number(state.delay_seconds)) + '</span>' +
    '</label>' +
    '<div class="form-group" style="margin-top:8px"><label>Wait</label>' +
      '<select id="lsDelay_' + key + '" onchange="lsWelcomeWaitChanged(\'' + key + '\')">' + waits + '</select>' +
      '<span style="font-size:12px;color:var(--text-secondary)">Off is the tick above. A person is welcomed once by email and once by text — joining another list does not send a second one.</span>' +
    '</div>' +
    (extra || '') +
    '<div class="form-group"><label>Template</label><select id="lsTpl_' + key + '">' +
      lsTemplateOptions(state.template_id, channel) + '</select></div>' +
    (channel === 'email'
      ? '<div class="form-group"><label>Subject</label><input type="text" id="lsSubject_' + key + '" value="' + fh(state.subject || '') + '"></div>'
      : '') +
    '<div class="form-group"><label>Message</label><textarea id="lsBody_' + key + '" rows="5">' + fh(state.body || '') + '</textarea></div>' +
  '</div>';
}

function lsWelcomeWaitChanged(key) {
  var sel = document.getElementById('lsDelay_' + key);
  var out = document.getElementById('lsWhen_' + key);
  if (sel && out) out.textContent = lsWaitLabel(parseInt(sel.value, 10));
}

function lsPaintWelcome() {
  var body = document.getElementById('modalBody');
  if (!body || !LS_WELCOME) return;
  var w = LS_WELCOME;
  var sms = w.sms_gateway || {};
  var price = Number(w.sms_price_cents_per_message || 0) / 100;
  var cap = Number(w.sms_monthly_cap_cents || 0) / 100;
  var smsNote = '<div style="font-size:12px;color:var(--text-secondary);margin:6px 0">' +
    (sms.connected
      ? 'Texts go through the fleet SMS gateway (MissedCall Respondr). Only a contact with a recorded opt-in is texted; STOP is honoured by the gateway.'
      : 'SMS gateway not connected for this workspace: ' + fh(sms.reason || 'unknown reason') + '. A text will not leave until it is connected.') +
    '<br>$' + price.toFixed(2) + ' per text · this month ' + (w.sms_sent_this_month || 0) + ' sent · monthly ceiling $' + cap.toFixed(2) +
    ' · quiet hours ' + (w.quiet_hours ? w.quiet_hours.start : 9) + ':00–' + (w.quiet_hours ? w.quiet_hours.end : 20) + ':00 in the contact\'s timezone (a text outside it waits for the morning).' +
    '</div>';
  body.innerHTML =
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">A welcome goes out after someone joins this list — once per person per channel in this workspace, so a person already welcomed by email on another list is not welcome-mailed again here. Editing here never changes another list.</p>' +
    lsChannelPanel('email', 'Welcome email', 'email', w.email, '') +
    lsChannelPanel('sms', 'Welcome text', 'sms', w.sms, smsNote);
}

async function lsSaveWelcome() {
  if (!LS_WELCOME_ID) return;
  function channelOf(key, channel) {
    var on = document.getElementById('lsOn_' + key);
    if (!on) return null;
    var out = {
      on: !!on.checked,
      delay_seconds: parseInt(document.getElementById('lsDelay_' + key).value, 10) || 0,
      template_id: document.getElementById('lsTpl_' + key).value,
      body: document.getElementById('lsBody_' + key).value
    };
    var subj = document.getElementById('lsSubject_' + key);
    if (subj) out.subject = subj.value;
    return out;
  }
  var payload = { email: channelOf('email', 'email'), sms: channelOf('sms', 'sms') };
  if (!payload.email) delete payload.email;
  if (!payload.sms) delete payload.sms;
  try {
    LS_WELCOME = await API.put('/lists/' + LS_WELCOME_ID + '/welcome', payload);
    lsPaintWelcome();
    toast('Welcome automation saved for this list.', 'success');
    loadListsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
