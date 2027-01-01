/* CoreSwift console module: sponsorships
 * SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the sponsorship book (sponsor,
 * city, placement, start date, end date, status), the ending reminders (30, 14 and 7 days before
 * the end date — what was sent, what was held and why), the rebook link that opens the right
 * city's calendar on that placement, the ONE Lapsed Sponsors list with a city tag on each person,
 * and the "record a sponsorship" form (the end date is optional — no end date, no email, and a
 * task for David).
 */

let SP_ROWS = [];
let SP_REPORT = null;
let SP_LAPSED = null;
let SP_CALENDARS = [];
let SP_OPEN = null;
let SP_DETAIL = null;
let SP_FILTER = { status: '', q: '' };
let SP_MSG = '';
let SP_FORM = { calendar_id: '', resource_id: '', sponsor_name: '', sponsor_email: '', start_date: '', end_date: '' };

function spDate(s) {
  if (!s) return '—';
  const d = String(s).slice(0, 10);
  try {
    const [y, m, dd] = d.split('-');
    return new Date(Number(y), Number(m) - 1, Number(dd)).toLocaleDateString(undefined, { year: 'numeric', month: 'long', day: 'numeric' });
  } catch (_) { return d; }
}

function spStatusClass(st) {
  if (st === 'active') return 'color:var(--success,#0f7b3e)';
  if (st === 'rebooked') return 'color:var(--info,#1d4ed8)';
  if (st === 'ended') return 'color:var(--text-secondary)';
  return 'color:var(--warning,#b54708)';
}

function sponsorshipsShell() {
  return '<h2>Sponsorships</h2>' +
    '<p class="config-desc" id="spGuideLine">Every ad-slot booking creates a sponsorship record — sponsor, city, placement, start date, end date (the last booked slot) and its status: Upcoming, Active, Ended or Rebooked. Two ending reminders are scheduled from the record, 30 days and 7 days before the end date, each naming the city, the placement, the end date and a link to rebook the same placement on that city&#39;s own calendar. A sponsorship never renews or charges. Adding a later slot moves the end date and the reminders move with it. When the same sponsor books the same city again with a later end date the earlier record is Rebooked and its remaining reminders stop. The day after a sponsorship ends without a rebooking the sponsor joins the one Lapsed Sponsors list and carries the city tag. A sponsorship with no end date gets no email and a task is created for you.</p>' +
    '<div id="spWrap" data-ops="sponsorships"><div class="loading-wrap"><div class="spinner"></div> Loading sponsorships...</div></div>';
}

async function sponsorshipsLoad() {
  const wrap = document.getElementById('spWrap');
  if (!wrap) return;
  try {
    const qs = [];
    if (SP_FILTER.status) qs.push('status=' + encodeURIComponent(SP_FILTER.status));
    if (SP_FILTER.q) qs.push('q=' + encodeURIComponent(SP_FILTER.q));
    const res = await API.get('/sponsorships' + (qs.length ? '?' + qs.join('&') : ''));
    SP_ROWS = res.sponsorships || [];
    SP_REPORT = res.report || {};
    SP_LAPSED = res.lapsed_list || null;
    SP_CALENDARS = res.calendars || [];
    if (!SP_FORM.calendar_id && SP_CALENDARS.length) SP_FORM.calendar_id = SP_CALENDARS[0].id;
    sponsorshipsRender();
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">Could not read the sponsorships: ' + escapeHtml(e.message || 'request failed') + '</p></div></div>';
  }
}

function spPlacementsFor(calendarId) {
  const cal = SP_CALENDARS.filter(function (c) { return c.id === calendarId; })[0];
  return (cal && cal.placements) || [];
}

function sponsorshipsRender() {
  const wrap = document.getElementById('spWrap');
  if (!wrap) return;
  const r = SP_REPORT || {};
  let html = '';
  if (SP_MSG) {
    html += '<div class="card" style="margin-bottom:12px"><div class="card-body"><p style="margin:0" data-ops="sponsorship-message">' + escapeHtml(SP_MSG) + '</p></div></div>';
  }
  html += card('📈 The report',
    '<div data-ops="sponsorship-report" style="display:flex;gap:18px;flex-wrap:wrap">' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Active</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.active || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Upcoming</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.upcoming || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Ended</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.ended || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Rebooked</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.rebooked || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Lapsed</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.lapsed || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Reminders scheduled / sent / held</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.reminders_scheduled || 0)) + ' / ' + escapeHtml(String(r.reminders_sent || 0)) + ' / ' + escapeHtml(String(r.reminders_held || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">No end date (no email)</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.with_no_end_date || 0)) + '</div></div>' +
    '</div>' +
    (SP_LAPSED ? '<p style="margin:10px 0 0;font-size:13px;color:var(--text-secondary)" data-ops="sponsorship-lapsed-list">Lapsed Sponsors list: <b>' + escapeHtml(SP_LAPSED.name) + '</b> — ' + escapeHtml(String(SP_LAPSED.member_count || 0)) + ' people, each carrying their city tag.</p>'
               : '<p style="margin:10px 0 0;font-size:13px;color:var(--text-secondary)" data-ops="sponsorship-lapsed-list">Lapsed Sponsors: nobody has lapsed yet. One list is created the first time a sponsor ends without rebooking, and each person carries the city tag.</p>'),
    '<button class="btn btn-secondary btn-sm" data-ops="sponsorship-run-due" onclick="spRunDue()">Run the sponsorship check &amp; send the reminders due now</button>');

  // The book
  let rows = '';
  if (!SP_ROWS.length) {
    rows = '<p style="margin:0;color:var(--text-secondary)">No sponsorships yet. One is created the moment a booking is made on an ad-slot calendar (a city&#39;s sponsor signup page), or you can record one below.</p>';
  } else {
    rows = '<div style="display:grid;gap:6px">';
    SP_ROWS.forEach(function (x) {
      const rem = x.reminders || {};
      const remLine = (rem.scheduled || 0) + ' scheduled · ' + (rem.sent || 0) + ' sent' + ((rem.held || 0) ? ' · ' + rem.held + ' held' : '');
      rows += '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid var(--border,#eee)" data-ops="sponsorship-row" data-id="' + escapeHtmlAttr(x.id) + '">' +
        '<div><b>' + escapeHtml(x.sponsor_name || x.sponsor_email || 'Sponsor') + '</b>' +
        (x.sponsor_email ? ' <span style="color:var(--text-secondary)">(' + escapeHtml(x.sponsor_email) + ')</span>' : '') +
        '<div style="font-size:12px;color:var(--text-secondary)">' +
          '<span data-ops="sponsorship-city" style="display:inline-block;padding:1px 7px;border-radius:10px;background:var(--bg-2,#f1f5f9);margin-right:6px">' + escapeHtml(x.city || 'no city') + '</span>' +
          escapeHtml(x.placement || '') + ' · ' + escapeHtml(spDate(x.start_date)) + ' → ' + escapeHtml(spDate(x.end_date)) +
          ' · ' + escapeHtml(remLine) +
        '</div></div>' +
        '<div style="display:flex;gap:8px;align-items:center"><span style="' + spStatusClass(x.status) + ';font-weight:600" data-ops="sponsorship-status">' + escapeHtml(x.status_label || x.status) + '</span>' +
        (x.rebook_link ? '<a class="btn btn-secondary btn-sm" href="' + escapeHtmlAttr(x.rebook_link) + '" target="_blank" rel="noopener">Rebook link</a>' : '') +
        '<button class="btn btn-secondary btn-sm" data-ops="sponsorship-open" onclick="spOpen(\'' + x.id + '\')">Open</button></div></div>';
    });
    rows += '</div>';
  }
  html += card('🤝 Sponsorships',
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px">' +
      '<select id="spStatusFilter" onchange="SP_FILTER.status=this.value;sponsorshipsLoad()"><option value="">All statuses</option><option value="active">Active</option><option value="upcoming">Upcoming</option><option value="ended">Ended</option><option value="rebooked">Rebooked</option></select>' +
      '<input id="spSearch" placeholder="Search sponsor, city or placement" value="' + escapeHtmlAttr(SP_FILTER.q) + '" onchange="SP_FILTER.q=this.value;sponsorshipsLoad()">' +
    '</div>' + rows);

  if (SP_DETAIL) html += spDetailHtml();
  html += spCreateHtml();
  wrap.innerHTML = html;
  const sel = document.getElementById('spStatusFilter');
  if (sel) sel.value = SP_FILTER.status || '';
}

function spDetailHtml() {
  const d = SP_DETAIL || {};
  const sp = d.sponsorship || {};
  const reminders = sp.reminders || [];
  const events = sp.events || [];
  let html = '<div class="card" style="margin-top:14px" data-ops="sponsorship-detail"><div class="card-body">' +
    '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap"><h3 style="margin:0">' + escapeHtml(sp.sponsor_name || sp.sponsor_email || 'Sponsorship') + ' — ' + escapeHtml(sp.city || '') + '</h3>' +
    '<span style="' + spStatusClass(sp.status) + ';font-weight:700">' + escapeHtml(sp.status_label || sp.status) + '</span></div>' +
    '<p style="margin:8px 0;font-size:13px;color:var(--text-secondary)">' + escapeHtml(sp.placement || '') + ' · ' + escapeHtml(sp.sponsor_email || '') + ' · ' + escapeHtml(spDate(sp.start_date)) + ' → ' + escapeHtml(spDate(sp.end_date)) + '</p>' +
    (sp.rebook_link ? '<p style="margin:6px 0;font-size:13px">Rebook link: <a href="' + escapeHtmlAttr(sp.rebook_link) + '" target="_blank" rel="noopener" data-ops="sponsorship-rebook-link">' + escapeHtml(sp.rebook_link) + '</a></p>' : '') +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:10px 0">' +
      '<input type="date" id="spEndDate" value="' + escapeHtmlAttr(sp.end_date || '') + '" title="End date (the last booked slot)">' +
      '<button class="btn btn-primary btn-sm" data-ops="sponsorship-set-end" onclick="spSetEnd(\'' + sp.id + '\')">Set the end date</button>' +
      '<button class="btn btn-secondary btn-sm" onclick="SP_DETAIL=null;sponsorshipsRender()">Close</button>' +
    '</div>';
  html += '<h4 style="margin:14px 0 6px;font-size:14px">Reminders</h4>';
  if (!reminders.length) {
    html += '<p style="margin:0;font-size:13px;color:var(--text-secondary)">' + (sp.end_date ? 'No reminder is scheduled yet — the check runs every few minutes.' : 'No end date, so no reminder is scheduled and no email goes out. Add the end date above.') + '</p>';
  } else {
    html += '<div style="display:grid;gap:6px">';
    reminders.forEach(function (m) {
      html += '<div style="border-top:1px solid var(--border,#eee);padding:6px 0;font-size:13px" data-ops="sponsorship-reminder">' +
        '<b>' + escapeHtml(String(m.days_before)) + ' days before</b> · due ' + escapeHtml(spDate(m.due_date)) + ' · <span>' + escapeHtml(m.status) + '</span>' +
        (m.reason ? ' · ' + escapeHtml(m.reason) : '') +
        (m.subject ? '<div style="color:var(--text-secondary);margin-top:2px">' + escapeHtml(m.subject) + '</div>' : '') +
        (m.body ? '<pre style="white-space:pre-wrap;font-size:12px;color:var(--text-secondary);margin:4px 0">' + escapeHtml(m.body) + '</pre>' : '') +
        '</div>';
    });
    html += '</div>';
  }
  if (events.length) {
    html += '<h4 style="margin:14px 0 6px;font-size:14px">What happened</h4><div style="display:grid;gap:4px">';
    events.forEach(function (e) {
      html += '<div style="font-size:13px;color:var(--text-secondary)" data-ops="sponsorship-event">' + escapeHtml(e.kind) + ' · ' + escapeHtml(spDate(e.at)) + '</div>';
    });
    html += '</div>';
  }
  html += '</div></div>';
  return html;
}

function spCreateHtml() {
  if (!SP_CALENDARS.length) return '';
  const cal = SP_CALENDARS.filter(function (c) { return c.id === SP_FORM.calendar_id; })[0] || SP_CALENDARS[0];
  const places = spPlacementsFor(cal.id);
  if (SP_FORM.calendar_id !== cal.id) { SP_FORM.calendar_id = cal.id; SP_FORM.resource_id = ''; }
  if (!SP_FORM.resource_id && places.length) SP_FORM.resource_id = places[0].id;
  return card('➕ Record a sponsorship',
    '<p style="margin:0 0 8px;font-size:13px;color:var(--text-secondary)">Every ad-slot booking records its own sponsorship automatically. Use this for a sponsorship sold offline. The end date is optional: without one nothing is emailed and a task is created for you.</p>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
      '<select id="spCal" onchange="SP_FORM.calendar_id=this.value;SP_FORM.resource_id=\'\';sponsorshipsRender()">' +
        SP_CALENDARS.map(function (c) { return '<option value="' + escapeHtmlAttr(c.id) + '"' + (c.id === cal.id ? ' selected' : '') + '>' + escapeHtml(c.city || c.name) + '</option>'; }).join('') +
      '</select>' +
      '<select id="spPlace" onchange="SP_FORM.resource_id=this.value">' +
        places.map(function (p) { return '<option value="' + escapeHtmlAttr(p.id) + '"' + (p.id === SP_FORM.resource_id ? ' selected' : '') + '>' + escapeHtml(p.name) + '</option>'; }).join('') +
      '</select>' +
      '<input id="spName" placeholder="Sponsor name" value="' + escapeHtmlAttr(SP_FORM.sponsor_name) + '" onchange="SP_FORM.sponsor_name=this.value">' +
      '<input id="spEmail" placeholder="Sponsor email" value="' + escapeHtmlAttr(SP_FORM.sponsor_email) + '" onchange="SP_FORM.sponsor_email=this.value">' +
      '<label style="font-size:12px;color:var(--text-secondary)">Start <input type="date" id="spStart" onchange="SP_FORM.start_date=this.value"></label>' +
      '<label style="font-size:12px;color:var(--text-secondary)">End <input type="date" id="spEnd" onchange="SP_FORM.end_date=this.value"></label>' +
      '<button class="btn btn-primary btn-sm" data-ops="sponsorship-create" onclick="spCreate()">Record it</button>' +
    '</div>');
}

async function spOpen(id) {
  try {
    const res = await API.get('/sponsorships/' + encodeURIComponent(id));
    SP_DETAIL = res;
    SP_OPEN = id;
    sponsorshipsRender();
  } catch (e) { SP_MSG = e.message || 'Could not open that sponsorship'; sponsorshipsRender(); }
}

async function spSetEnd(id) {
  const el = document.getElementById('spEndDate');
  const v = el ? el.value : '';
  try {
    await API.post('/sponsorships/' + encodeURIComponent(id) + '/end-date', { end_date: v || null });
    SP_MSG = v ? 'End date saved — the reminders moved with it.' : 'End date cleared. No reminder will send; a task has been created for you.';
    const res = await API.get('/sponsorships/' + encodeURIComponent(id));
    SP_DETAIL = res;
    await sponsorshipsLoad();
  } catch (e) { SP_MSG = e.message || 'Could not save the end date'; sponsorshipsRender(); }
}

async function spCreate() {
  try {
    const body = {
      calendar_id: SP_FORM.calendar_id,
      resource_id: SP_FORM.resource_id,
      sponsor_name: SP_FORM.sponsor_name,
      sponsor_email: SP_FORM.sponsor_email,
      start_date: SP_FORM.start_date || null,
      end_date: SP_FORM.end_date || null,
    };
    await API.post('/sponsorships', body);
    SP_MSG = 'Sponsorship recorded.';
    SP_FORM = { calendar_id: SP_FORM.calendar_id, resource_id: '', sponsor_name: '', sponsor_email: '', start_date: '', end_date: '' };
    await sponsorshipsLoad();
  } catch (e) { SP_MSG = e.message || 'Could not record that sponsorship'; sponsorshipsRender(); }
}

async function spRunDue() {
  try {
    const res = await API.post('/sponsorships/run-due', {});
    const ran = res.ran || {};
    SP_MSG = 'Checked: ' + (ran.active || 0) + ' active, ' + (ran.ended || 0) + ' ended, ' + (ran.reminders_sent || 0) + ' reminder(s) sent, ' + (ran.reminders_held || 0) + ' held for you.';
    await sponsorshipsLoad();
  } catch (e) { SP_MSG = e.message || 'The check could not run'; sponsorshipsRender(); }
}

TAB_RENDERERS['sponsorships'] = sponsorshipsShell;
TAB_LOADERS['sponsorships'] = sponsorshipsLoad;
