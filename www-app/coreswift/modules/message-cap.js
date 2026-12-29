/* CoreSwift console module: message-cap (kanban t_3381e438)
 * "Message cap" — how many automated messages ONE person may receive across every channel:
 * 2 in any 24 hours and 5 in any 7 days by default, with at most 1 marketing text a day and 3 a
 * week counted inside that total. Service messages (appointment reminders, receipts, renewal
 * notices) and messages a person writes by hand never count and are never held. A message over
 * the cap WAITS here until there is room, is skipped after 7 days, and is dropped the moment the
 * contact replies. Priority on each automation decides the order (High, Normal, Low).
 */

/* Inline guide content lives in modules/guide.js -> window.appGuidePages['message-cap']. */

const MSG_CAP_STATE = { settings: null, heldStatus: 'held' };

TAB_RENDERERS['message-cap'] = function messageCapRenderer() {
  return pageHeader('Message cap',
      'How many automated messages one person can receive — and what waits when the cap is full',
      '<button class="btn btn-secondary btn-sm" onclick="loadMessageCap()">Refresh</button>') +
    '<div class="config-desc" id="messageCapGuideLine" style="margin:-4px 0 12px">' +
      'Counted per person across every channel: 2 messages in any 24 hours and 5 in any 7 days ' +
      'unless you change the numbers below. At most 1 marketing text a day and 3 a week — counted ' +
      'inside that total. Service messages (appointment reminders, receipts, renewal notices) and ' +
      'messages you write by hand never count and are never held. A message over the cap waits ' +
      'until there is room (High priority first, then oldest first), is skipped after 7 days, and ' +
      'is dropped the moment the person replies.' +
    '</div>' +
    '<div id="messageCapSettings"></div>' +
    '<div id="messageCapHeld" style="margin-top:14px"></div>';
};

TAB_LOADERS['message-cap'] = function () { loadMessageCap(); };

async function loadMessageCap() {
  await loadMessageCapSettings();
  await loadMessageCapHeld();
}

function msgCapInput(id, label, value, help) {
  return '<div class="form-group" style="margin-bottom:8px">' +
    '<label for="' + id + '">' + escapeHtml(label) + '</label>' +
    '<input type="number" id="' + id + '" min="0" step="1" value="' + escapeHtmlAttr(String(value)) +
      '" style="max-width:140px">' +
    (help ? '<small style="color:var(--text-secondary)">' + escapeHtml(help) + '</small>' : '') +
    '</div>';
}

async function loadMessageCapSettings() {
  const el = document.getElementById('messageCapSettings');
  if (!el) return;
  let d;
  try { d = await API.get('/v1/message-cap/settings'); }
  catch (e) {
    el.innerHTML = card('Your message cap',
      '<p style="color:var(--error);margin:0">Could not read the message cap: ' + escapeHtml(e.message || String(e)) + '</p>', '');
    return;
  }
  MSG_CAP_STATE.settings = d;
  const html =
    '<div class="form-group"><label>Messages per person in any 24 hours</label>' +
      '<input type="number" id="msgCapDaily" min="0" step="1" value="' + escapeHtmlAttr(String(d.daily_max)) + '" style="max-width:140px"></div>' +
    '<div class="form-group"><label>Messages per person in any 7 days</label>' +
      '<input type="number" id="msgCapWeekly" min="0" step="1" value="' + escapeHtmlAttr(String(d.weekly_max)) + '" style="max-width:140px"></div>' +
    '<div class="form-group"><label>Marketing texts per person in any 24 hours</label>' +
      '<input type="number" id="msgCapSmsDaily" min="0" step="1" value="' + escapeHtmlAttr(String(d.sms_daily_max)) + '" style="max-width:140px">' +
      '<small style="color:var(--text-secondary)">Texts feel more intrusive — they have their own smaller cap, counted inside the overall one.</small></div>' +
    '<div class="form-group"><label>Marketing texts per person in any 7 days</label>' +
      '<input type="number" id="msgCapSmsWeekly" min="0" step="1" value="' + escapeHtmlAttr(String(d.sms_weekly_max)) + '" style="max-width:140px"></div>' +
    '<p class="config-desc" style="margin:6px 0 4px">' + escapeHtml(d.explain || '') + '</p>' +
    '<p class="config-desc" style="margin:0 0 10px">' + escapeHtml(d.review_note || '') + '</p>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<button class="btn btn-primary btn-sm" onclick="saveMessageCapSettings()">Save the cap</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="resetMessageCapSettings()">Back to the starting numbers</button>' +
    '</div>' +
    '<div id="msgCapSaveNote" class="config-desc" style="margin-top:8px"></div>';
  el.innerHTML = card('Your message cap', html, '');
}

async function saveMessageCapSettings(override) {
  const val = function (id, fallback) {
    if (override && override[id] !== undefined) return override[id];
    const elx = document.getElementById(id);
    const n = elx ? parseInt(elx.value, 10) : NaN;
    return isNaN(n) ? fallback : n;
  };
  const s = MSG_CAP_STATE.settings || { daily_max: 2, weekly_max: 5, sms_daily_max: 1, sms_weekly_max: 3 };
  const body = {
    daily_max: val('msgCapDaily', s.daily_max),
    weekly_max: val('msgCapWeekly', s.weekly_max),
    sms_daily_max: val('msgCapSmsDaily', s.sms_daily_max),
    sms_weekly_max: val('msgCapSmsWeekly', s.sms_weekly_max)
  };
  const note = document.getElementById('msgCapSaveNote');
  try {
    const r = await API.put('/v1/message-cap/settings', body);
    MSG_CAP_STATE.settings = r;
    toast('Message cap saved — ' + r.daily_max + ' in 24 hours, ' + r.weekly_max + ' in 7 days; texts ' +
      r.sms_daily_max + ' a day, ' + r.sms_weekly_max + ' a week.', 'success');
    loadMessageCapSettings();
  } catch (e) {
    if (note) note.innerHTML = '<span style="color:var(--error)">' + escapeHtml(e.message || String(e)) + '</span>';
    else toast('Could not save the cap: ' + ((e && e.message) || e), 'error');
  }
}

function resetMessageCapSettings() {
  const d = (MSG_CAP_STATE.settings && MSG_CAP_STATE.settings.defaults) ||
    { daily_max: 2, weekly_max: 5, sms_daily_max: 1, sms_weekly_max: 3 };
  saveMessageCapSettings(d);
}

async function loadMessageCapHeld() {
  const el = document.getElementById('messageCapHeld');
  if (!el) return;
  const status = MSG_CAP_STATE.heldStatus || 'held';
  let d;
  try { d = await API.get('/v1/message-cap/held?status=' + encodeURIComponent(status)); }
  catch (e) {
    el.innerHTML = card('Waiting messages',
      '<p style="color:var(--error);margin:0">Could not read the waiting messages: ' + escapeHtml(e.message || String(e)) + '</p>', '');
    return;
  }
  const items = Array.isArray(d.items) ? d.items : [];
  const filter = '<div style="display:flex;gap:8px;align-items:center;margin-bottom:8px;flex-wrap:wrap">' +
    '<label for="msgCapHeldStatus" style="font-size:13px;color:var(--text-secondary)">Show</label>' +
    '<select id="msgCapHeldStatus" onchange="MSG_CAP_STATE.heldStatus=this.value;loadMessageCapHeld()" style="width:auto">' +
      [['held', 'Waiting now'], ['sent', 'Sent when room freed'], ['skipped', 'Skipped after 7 days'],
       ['dropped', 'Dropped (reply / stop / consent)'], ['failed', 'Failed']]
        .map(function (o) { return '<option value="' + o[0] + '"' + (status === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; })
        .join('') +
    '</select>' +
    '<span class="config-desc">' + items.length + (items.length === 1 ? ' message' : ' messages') + '</span>' +
  '</div>';
  const PRIORITY = { high: 'High', normal: 'Normal', low: 'Low' };
  const rows = items.map(function (it) {
    const who = '<strong>' + escapeHtml(it.contact_name || it.contact_email || '—') + '</strong>' +
      (it.contact_email && it.contact_name ? '<div class="config-desc">' + escapeHtml(it.contact_email) + '</div>' : '');
    const when = it.held_at ? new Date(it.held_at).toLocaleString() : '—';
    const until = it.status === 'held' && it.expires_at ? new Date(it.expires_at).toLocaleDateString() : '—';
    return [
      who,
      escapeHtml(String(it.channel || '').toUpperCase()),
      escapeHtml(it.automation_name || it.automation_type || '—'),
      escapeHtml(PRIORITY[it.priority] || String(it.priority || 'Normal')),
      escapeHtml(it.source || ''),
      when,
      until,
      escapeHtml(it.reason || '')
    ];
  });
  const intro = status === 'held'
    ? '<p style="color:var(--text-secondary);margin:0 0 8px">Messages the cap is holding for a person right now. Each one goes out on its own when there is room — High priority first, then oldest first — after the stop rules and consent are checked again. After 7 days it is skipped and the sequence moves on.</p>'
    : '<p style="color:var(--text-secondary);margin:0 0 8px">Messages that already left the waiting list.</p>';
  el.innerHTML = card('Waiting messages', intro + filter +
    dataTable(['Person', 'Channel', 'Automation', 'Priority', 'From', 'Waiting since', 'Runs out', 'Why it waited'], rows,
      status === 'held' ? 'Nothing is waiting for room right now.' : 'No messages with this outcome.'), '');
}
