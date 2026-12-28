/* CoreSwift console module: call-list (kanban t_60fb3c21)
 * "Call today" — up to 25 people, ranked by the FIRST reason that fits, with a Call button and the
 * five results a person can pick after a call. Every result is saved on the contact's own timeline.
 * Nothing is sent or dialled by this app: the Call button is a link (the phone's dialer, or
 * MissedCall Respondr when the account has it connected).
 */

/* Inline guide content lives in modules/guide.js -> window.appGuidePages['call-list']. */

const CALL_LIST_STATE = { data: null, contactId: null, clientRef: null };

TAB_RENDERERS['call-list'] = function callListRenderer() {
  return pageHeader('Call today',
      'Up to 25 people, one row each, ranked by the first reason that fits today') +
    '<div class="config-desc" id="callListGuideLine" style="margin:-4px 0 12px">' +
      'Ranked by the first reason that fits: callback due, reply waiting, ready now, quote viewed, ' +
      'invoice overdue, hot score. Opted-out people, contacts with no dialable phone and anyone called ' +
      'in the last 24 hours (unless a callback is due) are left off. Each result goes on the contact\'s ' +
      'timeline, and Not interested also stops Sales follow-up.' +
    '</div>' +
    '<div id="callListMeta" class="config-desc" style="margin-bottom:12px"></div>' +
    '<div id="callListBody"><div class="loading-wrap"><div class="spinner"></div> Building today\'s list...</div></div>';
};

TAB_LOADERS['call-list'] = function () { loadCallList(); };

function callListReload() {
  const b = document.getElementById('callListBody');
  if (b) b.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Rebuilding...</div>';
  loadCallList();
}

async function loadCallList() {
  const el = document.getElementById('callListBody');
  if (!el) return;
  let d;
  try { d = await API.get('/v1/call-list/today'); }
  catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error)">' +
      'Could not load today\'s call list: ' + escapeHtml(e.message || String(e)) + '</p></div></div>';
    return;
  }
  CALL_LIST_STATE.data = d;
  const meta = document.getElementById('callListMeta');
  if (meta) {
    const day = (d.weekday || '') + ' ' + (d.today || '');
    meta.innerHTML = 'Today is ' + escapeHtml(day) + ' in ' + escapeHtml(d.timezone || 'your time zone') +
      '. ' + escapeHtml((d.call && d.call.line) || '') +
      ((d.notes && d.notes.length) ? '<br>' + d.notes.map(function (n) { return escapeHtml(n); }).join(' ') : '');
  }
  const entries = Array.isArray(d.entries) ? d.entries : [];
  const tiles = '<div style="display:flex;gap:10px;flex-wrap:wrap;margin-bottom:12px">' +
    callListTile('On the list', String(d.total || 0), false) +
    callListTile('Shown (max ' + escapeHtml(String(d.limit || 25)) + ')', String(d.shown || 0), false) +
    callListTile('Callbacks due', String((d.reason_counts && d.reason_counts['1']) || 0), false) +
    callListTile('Replies waiting', String((d.reason_counts && d.reason_counts['2']) || 0), false) +
    callListTile('Ready now', String((d.reason_counts && d.reason_counts['3']) || 0), false) +
    callListTile('Hot score', String((d.reason_counts && d.reason_counts['6']) || 0), false) +
    '</div>';
  if (!entries.length) {
    el.innerHTML = tiles +
      '<div class="card"><div class="card-body"><div class="empty-state">' +
      '<div class="empty-icon">📞</div><h3>Nobody to call right now</h3>' +
      '<p>No one in this account fits any of the reasons today. People appear here when a callback is due, ' +
      'a reply is waiting, someone is ready now or their score is hot — and leave again once they are ' +
      'called, opted out, or have no phone number that can be dialled.</p></div></div></div>';
    return;
  }
  const rows = entries.map(function (e) {
    const r = e.reason || {};
    const la = e.last_activity;
    const phone = e.phone ? escapeHtml(e.phone) : '—';
    const why = '<strong>' + escapeHtml(r.label || '—') + '</strong>' +
      (r.detail ? '<div class="config-desc" style="margin-top:2px">' + escapeHtml(r.detail) + '</div>' : '');
    const last = la ? escapeHtml(la.what || '') + '<div class="config-desc">' +
      escapeHtml(la.at ? new Date(la.at).toLocaleString() : '') + '</div>' : '<span class="config-desc">No activity yet</span>';
    const cid = escapeHtmlAttr(e.contact_id || '');
    const call = (e.call && e.call.href)
      ? '<a class="btn btn-primary btn-sm" data-ops="call-list-call" href="' + escapeHtmlAttr(e.call.href) + '"' +
        (e.call.mode === 'respondr' ? ' target="_blank" rel="noopener"' : '') +
        ' onclick="callListResultPrompt(\'' + cid + '\')">' + escapeHtml(e.call.label || 'Call') + '</a>'
      : '';
    const log = '<button type="button" class="btn btn-ghost btn-sm" data-ops="call-list-open-result" ' +
      'onclick="callListResultPrompt(\'' + cid + '\')">Log result</button>';
    return [ '<strong>' + escapeHtml(e.name || '—') + '</strong>' +
        (e.band ? ' <span class="badge">' + escapeHtml(e.band) + '</span>' : '') +
        (e.email ? '<div class="config-desc">' + escapeHtml(e.email) + '</div>' : ''),
      phone, why, last, '<div style="display:flex;gap:6px;flex-wrap:wrap">' + call + log + '</div>' ];
  });
  el.innerHTML = tiles + dataTable(['Name', 'Phone', 'Why they are on the list', 'Last activity', 'Call'],
    rows, 'Nobody to call right now.');
}

function callListTile(label, value, accent) {
  return '<div style="flex:1;min-width:120px;background:var(--bg-card);border:1px solid var(--border);' +
    'border-radius:10px;padding:10px 14px"><div style="font-size:11px;color:var(--text-muted);' +
    'text-transform:uppercase;letter-spacing:.04em">' + escapeHtml(label) + '</div>' +
    '<div style="font-size:20px;font-weight:700' + (accent ? ';color:var(--error)' : '') + '">' +
    escapeHtml(String(value)) + '</div></div>';
}

/* The result a person picks after the call. Opened by the Call link (the dial fires first) or by
   Log result. The client_ref is minted once per prompt, so a double press of Save is ONE result. */
function callListResultPrompt(contactId) {
  const d = CALL_LIST_STATE.data || {};
  const entry = (d.entries || []).filter(function (x) { return x.contact_id === contactId; })[0] || {};
  CALL_LIST_STATE.contactId = contactId;
  CALL_LIST_STATE.clientRef = 'cl-' + contactId + '-' + Date.now() + '-' +
    Math.random().toString(36).slice(2, 8);
  const opts = [
    ['reached', 'Reached — I spoke to them'],
    ['voicemail', 'Voice mail'],
    ['no_answer', 'No answer'],
    ['not_interested', 'Not interested — stop asking, remove from future lists'],
    ['callback', 'Call back on a date']
  ];
  const body = '<div class="config-desc" style="margin-bottom:10px">' +
      (entry.name ? 'Logging the call to <strong>' + escapeHtml(entry.name) + '</strong>. ' : '') +
      'The result is saved on the contact\'s timeline right away.</div>' +
    opts.map(function (o, i) {
      return '<label style="display:block;padding:8px 10px;border:1px solid var(--border);border-radius:8px;' +
        'margin-bottom:6px;cursor:pointer"><input type="radio" name="clOutcome" value="' + o[0] + '"' +
        (i === 0 ? ' checked' : '') + ' onchange="callListOutcomeChanged()"> ' + escapeHtml(o[1]) + '</label>';
    }).join('') +
    '<div class="form-group" id="clCallbackWrap" style="display:none">' +
      '<label>Call back on</label>' +
      '<input type="date" id="clCallbackDate" value="' +
        escapeHtmlAttr(new Date(Date.now() + 86400000).toISOString().slice(0, 10)) + '">' +
    '</div>' +
    '<div class="form-group"><label>Note (optional)</label>' +
      '<textarea id="clNote" rows="2" placeholder="Anything the next call should know"></textarea></div>';
  showModal('How did the call go?', body,
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" id="clSave" data-ops="call-list-save-result" ' +
      'onclick="callListSaveResult()">Save result</button>');
  callListOutcomeChanged();
}

function callListOutcomeChanged() {
  const picked = document.querySelector('input[name="clOutcome"]:checked');
  const wrap = document.getElementById('clCallbackWrap');
  if (wrap) wrap.style.display = (picked && picked.value === 'callback') ? '' : 'none';
}

async function callListSaveResult() {
  const picked = document.querySelector('input[name="clOutcome"]:checked');
  if (!picked) { toast('Pick what happened on the call', 'error'); return; }
  const outcome = picked.value;
  const body = { contact_id: CALL_LIST_STATE.contactId, outcome: outcome, client_ref: CALL_LIST_STATE.clientRef };
  if (outcome === 'callback') {
    const dt = document.getElementById('clCallbackDate');
    if (!dt || !dt.value) { toast('Pick the date to call them back', 'error'); return; }
    body.callback_on = dt.value;
  }
  const note = document.getElementById('clNote');
  if (note && note.value.trim()) body.note = note.value.trim();
  const btn = document.getElementById('clSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Saving...'; }
  try {
    const r = await API.post('/v1/call-list/results', body);
    const label = (r && r.result && r.result.outcome_label) || outcome;
    let msg = 'Saved: ' + label;
    if (r && r.sales_followup_stopped) msg += ' — Sales follow-up stopped';
    if (r && r.reply_task_closed) msg += ' — their waiting reply was marked answered';
    toast(msg, 'success');
    closeModal();
    loadCallList();
  } catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Save result'; }
    toast('Could not save the result: ' + (e.message || String(e)), 'error');
  }
}
