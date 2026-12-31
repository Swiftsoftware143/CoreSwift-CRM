/* CoreSwift console module: government bids
 * GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): one record per bid opportunity — title,
 * agency, solicitation number, link, bidding business, questions deadline, due date AND TIME with
 * its time zone, status, notes, tracked files and the agency contact. The book is sorted by the
 * NEXT DEADLINE. The owner's own reminder tasks (14, 7 and 2 days before the due date and 2 days
 * before the questions deadline — editable) live in the normal task list. A bid with no due date
 * is warned about at the top. A contact connected to a bid is never messaged automatically.
 */

let BI_ROWS = [];
let BI_REPORT = null;
let BI_SETTINGS = null;
let BI_STATUSES = [];
let BI_CONTACTS = [];
let BI_OPEN = null;
let BI_MSG = '';
let BI_FILTER = { status: '', q: '' };
let BI_FORM = { title: '', agency: '', solicitation_number: '', link: '', bidding_business: '', due_date: '', due_time: '', question_date: '', question_time: '', deadline_tz: 'America/New_York', status: 'reviewing', contact_id: '', notes: '' };
let BI_ZONES = ['America/New_York', 'America/Chicago', 'America/Denver', 'America/Los_Angeles', 'America/Phoenix', 'America/Anchorage', 'Pacific/Honolulu', 'America/Puerto_Rico', 'UTC'];

function biWhen(local) {
  if (!local) return '—';
  const s = String(local);
  try {
    const parts = s.split('T');
    const [y, m, d] = parts[0].split('-').map(Number);
    const [hh, mm] = (parts[1] || '00:00').split(':').map(Number);
    const dt = new Date(y, m - 1, d, hh, mm);
    return dt.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' }) + ' · ' +
      dt.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  } catch (_) { return s; }
}

function biDay(d) {
  if (!d) return '—';
  try {
    const [y, m, dd] = String(d).slice(0, 10).split('-').map(Number);
    return new Date(y, m - 1, dd).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
  } catch (_) { return String(d); }
}

function biDays(n) {
  if (n === null || n === undefined) return '—';
  if (n > 1) return 'in ' + n + ' days';
  if (n === 1) return 'tomorrow';
  if (n === 0) return 'today';
  if (n === -1) return 'yesterday';
  return Math.abs(n) + ' days ago';
}

function biStatusColor(st) {
  if (st === 'won') return 'color:var(--success,#0f7b3e);font-weight:700';
  if (st === 'submitted') return 'color:var(--info,#1d4ed8);font-weight:700';
  if (st === 'bidding') return 'color:var(--warning,#b54708);font-weight:700';
  if (st === 'lost' || st === 'no_bid') return 'color:var(--text-secondary);font-weight:600';
  return 'font-weight:600';
}

function biZoneSelect(id, value) {
  const list = BI_ZONES.slice();
  if (value && list.indexOf(value) === -1) list.unshift(value);
  return '<select id="' + id + '">' + list.map(function (z) {
    return '<option value="' + escapeHtmlAttr(z) + '"' + (z === value ? ' selected' : '') + '>' + escapeHtml(z) + '</option>';
  }).join('') + '</select>';
}

function bidsShell() {
  return '<h2>Government Bids</h2>' +
    '<p class="config-desc" id="biGuideLine">One record per government bid: the agency, the solicitation number, the link, which business is bidding, the questions deadline, the due date and time in its own time zone, the status (Reviewing, Bidding, Submitted, Won, Lost, No bid), notes, tracked file links and the agency contact. The list is sorted by the next deadline. You get your own tasks 14, 7 and 2 days before the due date and 2 days before the questions deadline (you can change those days). Moving a deadline moves its tasks; marking a bid Submitted, Lost or No bid clears the reminders still open; a bid added late skips the dates that have passed and gives you one task right away. A bid with no due date is flagged at the top. Nothing is ever emailed or texted to a contact connected to a bid.</p>' +
    '<div id="biWrap" data-ops="bids"><div class="loading-wrap"><div class="spinner"></div> Loading bids...</div></div>';
}

async function bidsLoad() {
  const wrap = document.getElementById('biWrap');
  if (!wrap) return;
  try {
    const qs = [];
    if (BI_FILTER.status) qs.push('status=' + encodeURIComponent(BI_FILTER.status));
    if (BI_FILTER.q) qs.push('q=' + encodeURIComponent(BI_FILTER.q));
    const res = await API.get('/bids' + (qs.length ? '?' + qs.join('&') : ''));
    BI_ROWS = res.bids || [];
    BI_REPORT = res.report || {};
    BI_SETTINGS = res.settings || {};
    BI_STATUSES = res.statuses || [];
    BI_CONTACTS = res.contacts || [];
    bidsRender();
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">Could not read the bids: ' + escapeHtml(e.message || 'request failed') + '</p></div></div>';
  }
}

function bidsRender() {
  const wrap = document.getElementById('biWrap');
  if (!wrap) return;
  const r = BI_REPORT || {};
  const by = r.by_status || {};
  let html = '';
  if (BI_MSG) {
    html += '<div class="card" style="margin-bottom:12px"><div class="card-body"><p style="margin:0" data-ops="bid-message">' + escapeHtml(BI_MSG) + '</p></div></div>';
  }
  // THE WARNING A BID WITHOUT A DUE DATE MUST SHOW (Card 17).
  if ((r.no_due_date || 0) > 0) {
    const names = (r.no_due_date_bids || []).map(function (b) { return '<b>' + escapeHtml(b.title) + '</b>'; }).join(', ');
    html += '<div class="card" style="margin-bottom:12px;border-left:4px solid var(--warning,#b54708)"><div class="card-body" data-ops="bid-no-due-warning">' +
      '<p style="margin:0"><b>' + escapeHtml(String(r.no_due_date)) + ' bid' + (r.no_due_date === 1 ? '' : 's') + ' ' + (r.no_due_date === 1 ? 'has' : 'have') + ' no due date, so no reminder can be scheduled:</b> ' + names + '.</p>' +
      '<p style="margin:6px 0 0;font-size:13px;color:var(--text-secondary)">Open each one below and add the due date and time — the reminders are then created straight away.</p></div></div>';
  }
  html += card('📈 The bid book',
    '<div data-ops="bid-report" style="display:flex;gap:18px;flex-wrap:wrap">' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Bids</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.total || 0)) + '</div></div>' +
      (BI_STATUSES || []).map(function (st) {
        return '<div><div style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(st.label) + '</div><div style="font-size:22px;font-weight:700" data-ops="bid-count-' + escapeHtmlAttr(st.value) + '">' + escapeHtml(String(by[st.value] || 0)) + '</div></div>';
      }).join('') +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Overdue (still open)</div><div style="font-size:22px;font-weight:700" data-ops="bid-overdue">' + escapeHtml(String(r.overdue || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Reminder tasks open</div><div style="font-size:22px;font-weight:700" data-ops="bid-open-tasks">' + escapeHtml(String(r.open_tasks || 0)) + '</div></div>' +
    '</div>');

  // The reminder days (David's starting values, editable).
  const st = BI_SETTINGS || {};
  const dueDays = (st.due_days_before || []).join(', ');
  const qDays = (st.question_days_before || []).join(', ');
  html += card('⏰ Reminder days for your own tasks',
    '<p style="margin:0 0 8px;font-size:13px;color:var(--text-secondary)">These are tasks in your task list — no email or text is sent to anyone. Change the days and every open bid&#39;s tasks are re-scheduled at once.</p>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
      '<label style="font-size:12px;color:var(--text-secondary)">Days before the due date<br><input id="biDueDays" data-ops="bid-due-days" value="' + escapeHtmlAttr(dueDays) + '" placeholder="14, 7, 2" style="width:130px"></label>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Days before the questions deadline<br><input id="biQDays" data-ops="bid-question-days" value="' + escapeHtmlAttr(qDays) + '" placeholder="2" style="width:130px"></label>' +
      '<button class="btn btn-secondary btn-sm" data-ops="bid-save-days" onclick="biSaveDays()">Save the days</button>' +
    '</div>');

  // The book, sorted by the next deadline (the server's order).
  let rows = '';
  if (!BI_ROWS.length) {
    rows = '<p style="margin:0;color:var(--text-secondary)">No bids yet. Add one below and its reminders are created the moment you save it.</p>';
  } else {
    rows = '<div style="display:grid;gap:6px">';
    BI_ROWS.forEach(function (x) {
      const statusOpts = (BI_STATUSES || []).map(function (s) {
        return '<option value="' + escapeHtmlAttr(s.value) + '"' + (s.value === x.status ? ' selected' : '') + '>' + escapeHtml(s.label) + '</option>';
      }).join('');
      rows += '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid var(--border,#eee)" data-ops="bid-row" data-id="' + escapeHtmlAttr(x.id) + '" data-deadline="' + escapeHtmlAttr(x.next_deadline || '') + '">' +
        '<div><b>' + escapeHtml(x.title) + '</b>' +
        (x.agency ? ' <span style="color:var(--text-secondary)">— ' + escapeHtml(x.agency) + '</span>' : '') +
        '<div style="font-size:12px;color:var(--text-secondary)">' +
          (x.solicitation_number ? 'Solicitation ' + escapeHtml(x.solicitation_number) + ' · ' : '') +
          (x.bidding_business ? 'Bidding: ' + escapeHtml(x.bidding_business) + ' · ' : '') +
          (x.due_local ? '<span data-ops="bid-row-due">Due ' + escapeHtml(biWhen(x.due_local)) + ' (' + escapeHtml(x.deadline_tz) + ') · ' + escapeHtml(biDays(x.days_to_due)) + '</span>' : '<span data-ops="bid-row-no-due" style="color:var(--warning,#b54708)">No due date</span>') +
          (x.question_local ? ' · Questions ' + escapeHtml(biWhen(x.question_local)) : '') +
          ' · ' + escapeHtml(String(x.open_tasks || 0)) + ' task' + (x.open_tasks === 1 ? '' : 's') + ' scheduled' +
          (x.contact_name ? ' · Agency contact: ' + escapeHtml(x.contact_name) : '') +
        '</div></div>' +
        '<div style="display:flex;gap:8px;align-items:center">' +
        '<select data-ops="bid-row-status" onchange="biStatus(\'' + x.id + '\', this.value)">' + statusOpts + '</select>' +
        '<span style="' + biStatusColor(x.status) + '" data-ops="bid-row-status-label">' + escapeHtml(x.status_label || x.status) + '</span>' +
        '<button class="btn btn-secondary btn-sm" data-ops="bid-open" onclick="biOpen(\'' + x.id + '\')">Open</button>' +
        '</div></div>';
    });
    rows += '</div>';
  }
  html += card('🏛 Government bids — sorted by the next deadline',
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px">' +
      '<select id="biStatusFilter" onchange="BI_FILTER.status=this.value;bidsLoad()"><option value="">All statuses</option>' +
        (BI_STATUSES || []).map(function (s) { return '<option value="' + escapeHtmlAttr(s.value) + '">' + escapeHtml(s.label) + '</option>'; }).join('') +
      '</select>' +
      '<input id="biSearch" placeholder="Search title, agency or solicitation number" value="' + escapeHtmlAttr(BI_FILTER.q) + '" onchange="BI_FILTER.q=this.value;bidsLoad()">' +
    '</div>' + rows);

  if (BI_OPEN) html += biDetailHtml();
  html += biCreateHtml();
  wrap.innerHTML = html;
  const sel = document.getElementById('biStatusFilter');
  if (sel) sel.value = BI_FILTER.status || '';
  biSyncForm();
}

function biDetailHtml() {
  const b = BI_OPEN || {};
  const tasks = b.tasks || [];
  const files = b.files || [];
  let html = '<div class="card" style="margin-top:14px" data-ops="bid-detail"><div class="card-body">' +
    '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap"><h3 style="margin:0">' + escapeHtml(b.title) + '</h3>' +
    '<span style="' + biStatusColor(b.status) + '" data-ops="bid-detail-status">' + escapeHtml(b.status_label || b.status) + '</span></div>' +
    '<p style="margin:4px 0 10px;font-size:13px;color:var(--text-secondary)">' +
      (b.agency ? escapeHtml(b.agency) + ' · ' : '') +
      (b.solicitation_number ? 'Solicitation ' + escapeHtml(b.solicitation_number) + ' · ' : '') +
      (b.bidding_business ? 'Bidding: ' + escapeHtml(b.bidding_business) + ' · ' : '') +
      (b.link ? '<a href="' + escapeHtmlAttr(b.link) + '" target="_blank" rel="noopener">Open the notice</a>' : 'No link') +
    '</p>';

  if (b.needs_due_date) {
    html += '<p style="margin:0 0 10px;color:var(--warning,#b54708)" data-ops="bid-detail-no-due"><b>No due date yet.</b> No due-date reminders can be scheduled until you add the date and time below.</p>';
  }

  // Status buttons: Submitted, Lost and No bid clear the reminders still open.
  html += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px" data-ops="bid-status-buttons">' +
    (BI_STATUSES || []).map(function (s) {
      const active = s.value === b.status;
      return '<button class="btn btn-secondary btn-sm" data-ops="bid-set-status-' + escapeHtmlAttr(s.value) + '" ' + (active ? 'disabled ' : '') + 'onclick="biStatus(\'' + b.id + '\', \'' + s.value + '\')">' + escapeHtml(s.label) + '</button>';
    }).join('') +
    '</div>';

  // The deadlines, with the zone.
  html += '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end;margin-bottom:10px" data-ops="bid-deadline-form">' +
    '<label style="font-size:12px;color:var(--text-secondary)">Due date<br><input type="date" id="biEdDueDate" data-ops="bid-edit-due-date" value="' + escapeHtmlAttr((b.due_local || '').slice(0, 10)) + '"></label>' +
    '<label style="font-size:12px;color:var(--text-secondary)">Due time<br><input type="time" id="biEdDueTime" data-ops="bid-edit-due-time" value="' + escapeHtmlAttr((b.due_local || '').slice(11, 16)) + '"></label>' +
    '<label style="font-size:12px;color:var(--text-secondary)">Questions deadline date<br><input type="date" id="biEdQDate" data-ops="bid-edit-question-date" value="' + escapeHtmlAttr((b.question_local || '').slice(0, 10)) + '"></label>' +
    '<label style="font-size:12px;color:var(--text-secondary)">Questions time<br><input type="time" id="biEdQTime" data-ops="bid-edit-question-time" value="' + escapeHtmlAttr((b.question_local || '').slice(11, 16)) + '"></label>' +
    '<label style="font-size:12px;color:var(--text-secondary)">Time zone<br>' + biZoneSelect('biEdZone', b.deadline_tz || 'America/New_York') + '</label>' +
    '<button class="btn btn-primary btn-sm" data-ops="bid-save-deadlines" onclick="biSaveDeadlines()">Save the deadlines</button>' +
    '</div>' +
    '<p style="margin:0 0 10px;font-size:12px;color:var(--text-secondary)">Clear a deadline (both the date and the time) to remove it. Moving a deadline moves its reminder tasks; a reminder date that has already passed is skipped.</p>';

  // The agency contact (never messaged automatically).
  const opts = ['<option value="">No contact</option>'].concat((BI_CONTACTS || []).map(function (c) {
    return '<option value="' + escapeHtmlAttr(c.id) + '"' + (c.id === b.contact_id ? ' selected' : '') + '>' + escapeHtml(c.label || c.name) + '</option>';
  })).join('');
  html += '<div style="margin-bottom:10px"><label style="font-size:12px;color:var(--text-secondary)">Contact at the agency — never sent an automated email or text<br>' +
    '<select id="biEdContact" data-ops="bid-edit-contact" onchange="biSetContact(\'' + b.id + '\', this.value)">' + opts + '</select></label></div>';

  // Notes.
  html += '<label style="font-size:12px;color:var(--text-secondary)">Notes<br><textarea id="biEdNotes" data-ops="bid-edit-notes" rows="3" style="width:100%">' + escapeHtml(b.notes || '') + '</textarea></label>' +
    '<div style="margin:6px 0 12px"><button class="btn btn-secondary btn-sm" data-ops="bid-save-notes" onclick="biSaveNotes()">Save the notes</button></div>';

  // Files (tracked links).
  let fl = '';
  if (!files.length) {
    fl = '<p style="margin:0;font-size:13px;color:var(--text-secondary)">No files tracked yet.</p>';
  } else {
    fl = '<div style="display:grid;gap:4px">' + files.map(function (f, i) {
      return '<div style="display:flex;gap:8px;align-items:center" data-ops="bid-file-row"><span>' + escapeHtml(f.name || f.url) + '</span>' +
        (f.url ? '<a href="' + escapeHtmlAttr(f.url) + '" target="_blank" rel="noopener">open</a>' : '') +
        '<button class="btn btn-secondary btn-sm" data-ops="bid-file-remove" onclick="biRemoveFile(' + i + ')">Remove</button></div>';
    }).join('') + '</div>';
  }
  html += '<h4 style="margin:0 0 6px">Files</h4>' + fl +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px">' +
      '<input id="biFileName" placeholder="File name" data-ops="bid-file-name">' +
      '<input id="biFileUrl" placeholder="https://link to the file" data-ops="bid-file-url" style="min-width:220px">' +
      '<button class="btn btn-secondary btn-sm" data-ops="bid-file-add" onclick="biAddFile()">Add a file link</button>' +
    '</div>';

  // The reminder tasks.
  let tl = '';
  if (!tasks.length) {
    tl = '<p style="margin:0;font-size:13px;color:var(--text-secondary)">No reminder tasks for this bid — it has no deadline yet, or the bid is closed.</p>';
  } else {
    tl = '<div style="display:grid;gap:4px">' + tasks.map(function (t) {
      return '<div style="display:flex;gap:10px;flex-wrap:wrap" data-ops="bid-task-row">' +
        '<span>' + escapeHtml(t.kind_label) + ' · ' + (t.days_before === 0 ? 'right away' : t.days_before + ' days before') + '</span>' +
        '<span>task due ' + escapeHtml(biDay(t.due_date)) + '</span>' +
        '<span data-ops="bid-task-status">' + escapeHtml(t.status === 'open' ? 'scheduled' : 'cleared' + (t.cleared_reason ? ' — ' + t.cleared_reason : '')) + '</span>' +
      '</div>';
    }).join('') + '</div>';
  }
  html += '<h4 style="margin:14px 0 6px">Reminder tasks</h4>' + tl;

  html += '<div style="margin-top:12px"><button class="btn btn-secondary btn-sm" onclick="BI_OPEN=null;bidsRender()">Close</button></div>' +
    '</div></div>';
  return html;
}

function biCreateHtml() {
  const opts = ['<option value="">No contact</option>'].concat((BI_CONTACTS || []).map(function (c) {
    return '<option value="' + escapeHtmlAttr(c.id) + '"' + (c.id === (BI_FORM.contact_id || '') ? ' selected' : '') + '>' + escapeHtml(c.label || c.name) + '</option>';
  })).join('');
  return card('➕ Add a bid',
    '<div style="display:grid;gap:10px;max-width:760px" data-ops="bid-create-form">' +
      '<label style="font-size:12px;color:var(--text-secondary)">Title — what the opportunity is<br><input id="biTitle" data-ops="bid-new-title" value="' + escapeHtmlAttr(BI_FORM.title) + '" onchange="BI_FORM.title=this.value" style="width:100%"></label>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Agency<br><input id="biAgency" data-ops="bid-new-agency" value="' + escapeHtmlAttr(BI_FORM.agency) + '" onchange="BI_FORM.agency=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Solicitation number<br><input id="biSol" data-ops="bid-new-solicitation" value="' + escapeHtmlAttr(BI_FORM.solicitation_number) + '" onchange="BI_FORM.solicitation_number=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Bidding business<br><input id="biBiz" data-ops="bid-new-business" value="' + escapeHtmlAttr(BI_FORM.bidding_business) + '" onchange="BI_FORM.bidding_business=this.value"></label>' +
      '</div>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Link to the notice<br><input id="biLink" data-ops="bid-new-link" placeholder="https://" value="' + escapeHtmlAttr(BI_FORM.link) + '" onchange="BI_FORM.link=this.value" style="width:100%"></label>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Due date<br><input type="date" id="biDueDate" data-ops="bid-new-due-date" value="' + escapeHtmlAttr(BI_FORM.due_date) + '" onchange="BI_FORM.due_date=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Due time<br><input type="time" id="biDueTime" data-ops="bid-new-due-time" value="' + escapeHtmlAttr(BI_FORM.due_time) + '" onchange="BI_FORM.due_time=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Questions deadline date<br><input type="date" id="biQDate" data-ops="bid-new-question-date" value="' + escapeHtmlAttr(BI_FORM.question_date) + '" onchange="BI_FORM.question_date=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Questions time<br><input type="time" id="biQTime" data-ops="bid-new-question-time" value="' + escapeHtmlAttr(BI_FORM.question_time) + '" onchange="BI_FORM.question_time=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Time zone<br>' + biZoneSelect('biZone', BI_FORM.deadline_tz) + '</label>' +
      '</div>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Status<br><select id="biNewStatus" data-ops="bid-new-status" onchange="BI_FORM.status=this.value">' +
          (BI_STATUSES || []).map(function (s) { return '<option value="' + escapeHtmlAttr(s.value) + '"' + (s.value === BI_FORM.status ? ' selected' : '') + '>' + escapeHtml(s.label) + '</option>'; }).join('') +
        '</select></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Contact at the agency — never sent an automated email or text<br>' +
        '<select id="biNewContact" data-ops="bid-new-contact" onchange="BI_FORM.contact_id=this.value">' + opts + '</select></label>' +
      '</div>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Notes<br><textarea id="biNotes" data-ops="bid-new-notes" rows="2" style="width:100%" onchange="BI_FORM.notes=this.value">' + escapeHtml(BI_FORM.notes) + '</textarea></label>' +
      '<div><button class="btn btn-primary" data-ops="bid-create" onclick="biCreate()">Save the bid</button></div>' +
    '</div>');
}

function biSyncForm() {
  const z = document.getElementById('biZone');
  if (z) z.value = BI_FORM.deadline_tz;
}

async function biOpen(id) {
  try {
    const res = await API.get('/bids/' + id);
    BI_OPEN = res.bid;
    BI_MSG = '';
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'Could not open that bid'; bidsRender(); }
}

async function biStatus(id, status) {
  try {
    const res = await API.patch('/bids/' + id, { status: status });
    BI_OPEN = res.bid || BI_OPEN;
    BI_MSG = 'Bid marked ' + (res.bid && res.bid.status_label ? res.bid.status_label : status) + '.';
    await bidsLoad();
    if (BI_OPEN && res.bid) { BI_OPEN = res.bid; bidsRender(); }
  } catch (e) { BI_MSG = e.message || 'The status could not be saved'; bidsRender(); }
}

async function biSaveDeadlines() {
  if (!BI_OPEN) return;
  const dDate = (document.getElementById('biEdDueDate') || {}).value || '';
  const dTime = (document.getElementById('biEdDueTime') || {}).value || '';
  const qDate = (document.getElementById('biEdQDate') || {}).value || '';
  const qTime = (document.getElementById('biEdQTime') || {}).value || '';
  const zone = (document.getElementById('biEdZone') || {}).value || BI_OPEN.deadline_tz;
  const due = dDate ? (dDate + 'T' + (dTime || '23:59')) : '';
  const q = qDate ? (qDate + 'T' + (qTime || '23:59')) : '';
  try {
    const res = await API.patch('/bids/' + BI_OPEN.id, { due_at: due, question_deadline: q, deadline_tz: zone });
    BI_OPEN = res.bid;
    BI_MSG = 'Deadlines saved. ' + ((res.bid && res.bid.open_tasks) || 0) + ' reminder task(s) scheduled.';
    await bidsLoad();
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'The deadlines could not be saved'; bidsRender(); }
}

async function biSetContact(id, contactId) {
  try {
    const res = await API.patch('/bids/' + id, { contact_id: contactId || '' });
    BI_OPEN = res.bid;
    BI_MSG = contactId ? 'Contact linked — nothing automated will ever be sent to them.' : 'Contact removed.';
    await bidsLoad();
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'The contact could not be saved'; bidsRender(); }
}

async function biSaveNotes() {
  if (!BI_OPEN) return;
  const notes = (document.getElementById('biEdNotes') || {}).value || '';
  try {
    const res = await API.patch('/bids/' + BI_OPEN.id, { notes: notes });
    BI_OPEN = res.bid;
    BI_MSG = 'Notes saved.';
    await bidsLoad();
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'The notes could not be saved'; bidsRender(); }
}

async function biAddFile() {
  if (!BI_OPEN) return;
  const name = (document.getElementById('biFileName') || {}).value || '';
  const url = (document.getElementById('biFileUrl') || {}).value || '';
  if (!url.trim()) { BI_MSG = 'A file needs a link that starts with http:// or https://'; bidsRender(); return; }
  const files = (BI_OPEN.files || []).slice();
  files.push({ name: name.trim() || url.trim(), url: url.trim() });
  try {
    const res = await API.patch('/bids/' + BI_OPEN.id, { files: files });
    BI_OPEN = res.bid;
    BI_MSG = 'File link saved.';
    await bidsLoad();
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'The file could not be saved'; bidsRender(); }
}

async function biRemoveFile(index) {
  if (!BI_OPEN) return;
  const files = (BI_OPEN.files || []).slice();
  files.splice(index, 1);
  try {
    const res = await API.patch('/bids/' + BI_OPEN.id, { files: files });
    BI_OPEN = res.bid;
    BI_MSG = 'File link removed.';
    await bidsLoad();
    bidsRender();
  } catch (e) { BI_MSG = e.message || 'The file could not be removed'; bidsRender(); }
}

async function biSaveDays() {
  const dueRaw = (document.getElementById('biDueDays') || {}).value || '';
  const qRaw = (document.getElementById('biQDays') || {}).value || '';
  const nums = function (raw) {
    return raw.split(',').map(function (v) { return parseInt(v.trim(), 10); }).filter(function (n) { return !isNaN(n); });
  };
  try {
    const res = await API.put('/bids/settings', { due_days_before: nums(dueRaw), question_days_before: nums(qRaw) });
    BI_SETTINGS = res.settings;
    BI_MSG = 'Reminder days saved. ' + (res.bids_rescheduled || 0) + ' bid(s) re-scheduled.';
    await bidsLoad();
  } catch (e) { BI_MSG = e.message || 'Those days were not accepted'; bidsRender(); }
}

async function biCreate() {
  const zone = (document.getElementById('biZone') || {}).value || 'America/New_York';
  const due = BI_FORM.due_date ? (BI_FORM.due_date + 'T' + (BI_FORM.due_time || '23:59')) : '';
  const q = BI_FORM.question_date ? (BI_FORM.question_date + 'T' + (BI_FORM.question_time || '23:59')) : '';
  const body = {
    title: BI_FORM.title,
    agency: BI_FORM.agency,
    solicitation_number: BI_FORM.solicitation_number,
    link: BI_FORM.link,
    bidding_business: BI_FORM.bidding_business,
    due_at: due,
    question_deadline: q,
    deadline_tz: zone,
    status: BI_FORM.status,
    notes: BI_FORM.notes,
    contact_id: BI_FORM.contact_id || '',
  };
  try {
    const res = await API.post('/bids', body);
    BI_MSG = 'Bid saved. ' + ((res.bid && res.bid.open_tasks) || 0) + ' reminder task(s) scheduled.';
    BI_FORM = { title: '', agency: '', solicitation_number: '', link: '', bidding_business: '', due_date: '', due_time: '', question_date: '', question_time: '', deadline_tz: zone, status: 'reviewing', contact_id: '', notes: '' };
    await bidsLoad();
  } catch (e) { BI_MSG = e.message || 'The bid could not be saved'; bidsRender(); }
}

TAB_RENDERERS['bids'] = bidsShell;
TAB_LOADERS['bids'] = bidsLoad;
