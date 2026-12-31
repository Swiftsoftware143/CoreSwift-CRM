/* CoreSwift console module: dispatch
 * THE DISPATCH ARM (kanban t_e5e36ed6): CoreSwift owns the booking, dispatch owns the work.
 * One screen for the owner: the switch (dispatch off / on and how long a subcontractor has to
 * accept), the subcontractors the work can be sent to, and every job colour-coded by its real
 * status so a problem is visible without opening anything:
 *   yellow  Dispatched — waiting for the subcontractor to accept
 *   blue    Accepted
 *   purple  On the way / in progress
 *   green   Completed
 *   red     Alert — not accepted by the deadline
 * The money rule is printed on every job: done is NOT paid. A job only turns paid once the payout
 * is confirmed. Every action on this screen is the same handler the API door calls.
 */

let DI_SETTINGS = null;
let DI_JOBS = [];
let DI_SUBS = [];
let DI_MSG = '';
let DI_LOAD_ERR = '';
let DI_FORM = { booking_id: '', customer_name: '', customer_phone: '', niche: '', scheduled_at: '' };
let DI_SUB_FORM = { name: '', email: '', phone: '', niches: '' };
let DI_OPEN = null;

const DI_COLOURS = {
  booked: { dot: '#9ca3af', label: 'New booking — nobody sent yet' },
  assigned: { dot: '#f59e0b', label: 'Dispatched — waiting for the subcontractor to accept' },
  accepted: { dot: '#3b82f6', label: 'Confirmed' },
  en_route: { dot: '#8b5cf6', label: 'On the way' },
  in_progress: { dot: '#8b5cf6', label: 'In progress' },
  done: { dot: '#10b981', label: 'Completed' },
  paid: { dot: '#10b981', label: 'Completed and paid' },
  cancelled: { dot: '#ef4444', label: 'Cancelled' },
};

function diWhen(iso) {
  if (!iso) return '—';
  try {
    return new Date(iso).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  } catch (_) { return String(iso); }
}

function diColour(job) {
  if (job.arrival_overdue) {
    return '<span style="display:inline-flex;align-items:center;gap:6px" data-ops="dispatch-status" data-status="arrival-overdue"><span style="width:10px;height:10px;border-radius:50%;background:#ef4444"></span>Alert — nobody on site 15 minutes past the promised window</span>';
  }
  if (job.acceptance_overdue) {
    const red = DI_COLOURS.cancelled;
    return '<span style="display:inline-flex;align-items:center;gap:6px" data-ops="dispatch-status" data-status="overdue"><span style="width:10px;height:10px;border-radius:50%;background:' + red.dot + '"></span>Alert — not accepted by the deadline</span>';
  }
  const c = DI_COLOURS[job.status] || { dot: '#9ca3af', label: job.status };
  return '<span style="display:inline-flex;align-items:center;gap:6px" data-ops="dispatch-status" data-status="' + escapeHtmlAttr(job.status) + '"><span style="width:10px;height:10px;border-radius:50%;background:' + c.dot + '"></span>' + escapeHtml(c.label) + '</span>';
}

function diSubName(id) {
  if (!id) return '—';
  const s = DI_SUBS.find(function (x) { return x.id === id; });
  return s ? s.name : '—';
}

function dispatchShell() {
  return '<h2>Dispatch</h2>' +
    '<p class="config-desc" id="diGuideLine">CoreSwift takes the booking; dispatch gets the work done. Switch dispatch on for this account, add the subcontractors you send work to, and watch every job by its real status: yellow means it has been sent and the subcontractor has not accepted yet, blue means accepted, purple means on the way or in progress, green means completed, and red means it was not accepted by the deadline. Completed is never the same as paid — a job only turns paid when you confirm the money went out.</p>' +
    '<div id="diWrap" data-ops="dispatch"><div class="loading-wrap"><div class="spinner"></div> Loading dispatch...</div></div>';
}

async function dispatchLoad() {
  const wrap = document.getElementById('diWrap');
  if (!wrap) return;
  DI_LOAD_ERR = '';
  try {
    const sres = await API.get('/dispatch/settings');
    DI_SETTINGS = sres.settings || {};
    if (DI_SETTINGS.enabled) {
      try {
        const jres = await API.get('/dispatch/jobs?limit=100');
        DI_JOBS = jres.jobs || [];
      } catch (e) { DI_JOBS = []; DI_LOAD_ERR = e.message || 'the jobs could not be read'; }
      try {
        const cres = await API.get('/dispatch/contractors');
        DI_SUBS = cres.contractors || [];
      } catch (e) { DI_SUBS = []; }
    } else {
      DI_JOBS = [];
      DI_SUBS = [];
    }
    dispatchRender();
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">Could not read dispatch: ' + escapeHtml(e.message || 'request failed') + '</p></div></div>';
  }
}

function dispatchRender() {
  const wrap = document.getElementById('diWrap');
  if (!wrap) return;
  const st = DI_SETTINGS || { enabled: false, accept_minutes: 60 };
  let html = '';

  if (DI_MSG) {
    html += '<div class="card" style="margin-bottom:12px"><div class="card-body"><p style="margin:0" data-ops="dispatch-message">' + escapeHtml(DI_MSG) + '</p></div></div>';
  }
  if (DI_LOAD_ERR) {
    html += '<div class="card" style="margin-bottom:12px;border-left:4px solid var(--error,#ef4444)"><div class="card-body"><p style="margin:0" data-ops="dispatch-load-error">' + escapeHtml(DI_LOAD_ERR) + '</p></div></div>';
  }

  // THE SWITCH
  html += card('🔌 Dispatch for this account',
    '<div data-ops="dispatch-switch" style="display:flex;gap:14px;flex-wrap:wrap;align-items:flex-end">' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Dispatch is</div>' +
        '<div style="font-size:20px;font-weight:700" data-ops="dispatch-state">' + (st.enabled ? 'ON' : 'OFF') + '</div></div>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Minutes a subcontractor has to accept<br>' +
        '<input id="diAcceptMinutes" data-ops="dispatch-accept-minutes" type="number" min="5" max="1440" value="' + escapeHtmlAttr(String(st.accept_minutes || 60)) + '" style="width:110px"></label>' +
      '<button class="btn ' + (st.enabled ? 'btn-secondary' : 'btn-primary') + ' btn-sm" data-ops="dispatch-toggle" onclick="diToggle(' + (st.enabled ? 'false' : 'true') + ')">' + (st.enabled ? 'Switch dispatch off' : 'Switch dispatch on') + '</button>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Miles from the job a start may be before it is flagged<br>' +
        '<input id="diGpsTol" data-ops="dispatch-gps-tolerance" type="number" step="0.05" min="0.05" max="5" value="' + escapeHtmlAttr(String(st.gps_tolerance_miles != null ? st.gps_tolerance_miles : 0.2)) + '" style="width:110px"></label>' +
      '<button class="btn btn-secondary btn-sm" data-ops="dispatch-save-minutes" onclick="diSaveMinutes()">Save the deadline</button>' +
    '</div>' +
    '<p style="margin:10px 0 0;font-size:13px;color:var(--text-secondary)">' +
      (st.enabled
        ? 'Dispatch is on for this account. Jobs sent from a booking can be dispatched, and the directory sees real answers.'
        : 'While dispatch is off, anything that tries to create or move a job is told plainly that dispatch is not switched on for this account yet — nothing fails silently.') +
    '</p>');

  if (st.enabled) {
    // THE BOARD
    const counts = { booked: 0, assigned: 0, accepted: 0, en_route: 0, in_progress: 0, done: 0, paid: 0, overdue: 0 };
    DI_JOBS.forEach(function (j) {
      if (counts[j.status] !== undefined) counts[j.status] += 1;
      if (j.acceptance_overdue) counts.overdue += 1;
    });
    html += card('🚚 The board',
      '<div data-ops="dispatch-counts" style="display:flex;gap:18px;flex-wrap:wrap;margin-bottom:12px">' +
        [['Waiting to accept', counts.assigned], ['Overdue', counts.overdue], ['Accepted', counts.accepted], ['On the way / working', counts.en_route + counts.in_progress], ['Completed', counts.done], ['Paid', counts.paid], ['New bookings', counts.booked]]
          .map(function (p) { return '<div><div style="font-size:12px;color:var(--text-secondary)">' + p[0] + '</div><div style="font-size:20px;font-weight:700">' + p[1] + '</div></div>'; }).join('') +
      '</div>' +
      (DI_JOBS.length ? DI_JOBS.map(diJobRow).join('') : '<p style="margin:0;color:var(--text-secondary)">No jobs yet. A job is created the moment a booking is dispatched to you, or add one below.</p>'));

    // ADD A SUBCONTRACTOR
    html += card('🧰 Subcontractors you send work to',
      (DI_SUBS.length
        ? '<div style="display:grid;gap:6px;margin-bottom:12px">' + DI_SUBS.map(function (s) {
            return '<div data-ops="dispatch-sub-row" data-id="' + escapeHtmlAttr(s.id) + '" style="padding:6px 0;border-bottom:1px solid var(--border,#eee)"><b>' + escapeHtml(s.name) + '</b>' +
              (s.email ? ' <span style="color:var(--text-secondary)">' + escapeHtml(s.email) + '</span>' : '') +
              (s.phone ? ' · ' + escapeHtml(s.phone) : '') +
              ((s.niches || []).length ? ' · ' + escapeHtml((s.niches || []).join(', ')) : '') + '</div>';
          }).join('') + '</div>'
        : '<p style="margin:0 0 10px;color:var(--text-secondary)">Nobody yet — add the first subcontractor so work can be sent to them.</p>') +
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Name<br><input id="diSubName" data-ops="dispatch-sub-name" value="' + escapeHtmlAttr(DI_SUB_FORM.name) + '" oninput="DI_SUB_FORM.name=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Email<br><input id="diSubEmail" data-ops="dispatch-sub-email" value="' + escapeHtmlAttr(DI_SUB_FORM.email) + '" oninput="DI_SUB_FORM.email=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Phone<br><input id="diSubPhone" data-ops="dispatch-sub-phone" value="' + escapeHtmlAttr(DI_SUB_FORM.phone) + '" oninput="DI_SUB_FORM.phone=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">What they work on<br><input id="diSubNiches" data-ops="dispatch-sub-niches" placeholder="plumbing, appliance repair" value="' + escapeHtmlAttr(DI_SUB_FORM.niches) + '" oninput="DI_SUB_FORM.niches=this.value"></label>' +
        '<button class="btn btn-primary btn-sm" data-ops="dispatch-sub-add" onclick="diAddSub()">Add subcontractor</button>' +
      '</div>');

    // ADD A JOB
    html += card('➕ Add a job',
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Booking reference<br><input id="diBookingId" data-ops="dispatch-job-booking" placeholder="the booking this job is for" value="' + escapeHtmlAttr(DI_FORM.booking_id) + '" oninput="DI_FORM.booking_id=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Customer<br><input id="diCustName" data-ops="dispatch-job-customer" value="' + escapeHtmlAttr(DI_FORM.customer_name) + '" oninput="DI_FORM.customer_name=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Phone<br><input id="diCustPhone" data-ops="dispatch-job-phone" value="' + escapeHtmlAttr(DI_FORM.customer_phone) + '" oninput="DI_FORM.customer_phone=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Work type<br><input id="diNiche" data-ops="dispatch-job-niche" value="' + escapeHtmlAttr(DI_FORM.niche) + '" oninput="DI_FORM.niche=this.value"></label>' +
        '<button class="btn btn-primary btn-sm" data-ops="dispatch-job-add" onclick="diCreateJob()">Add the job</button>' +
      '</div>' +
      '<p style="margin:8px 0 0;font-size:12px;color:var(--text-secondary)">Adding the same booking reference twice never makes a second job — you get the one that already exists. The subcontractor\'s link lasts until 7 days after the job\'s own date, and dies at once if you cancel the job or give it to somebody else.</p>');
  }

  wrap.innerHTML = html;
}

function diJobRow(j) {
  const id = escapeHtmlAttr(j.id);
  const steps = [];
  if (j.status === 'booked') {
    steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-offer-all" onclick="diOfferAll(\'' + id + '\')">Offer to all subs</button>');
  }
  if (j.status === 'booked' || j.status === 'assigned' || j.status === 'accepted') {
    const opts = DI_SUBS.length
      ? DI_SUBS.map(function (s) { return '<option value="' + escapeHtmlAttr(s.id) + '"' + (s.id === j.subcontractor_id ? ' disabled' : '') + '>' + escapeHtml(s.name) + (s.id === j.subcontractor_id ? ' (has it)' : '') + '</option>'; }).join('')
      : '<option value="">Add a subcontractor first</option>';
    const label = j.status === 'booked' ? 'Send to them' : 'Give it to someone else';
    steps.push('<select id="diAssign_' + id + '" data-ops="dispatch-assign-pick">' + opts + '</select>' +
      '<button class="btn btn-primary btn-sm" data-ops="dispatch-assign" onclick="diStep(\'' + id + '\',\'assign\')"' + (DI_SUBS.length ? '' : ' disabled') + '>' + label + '</button>');
  }
  if (j.status === 'assigned') steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-accept" onclick="diStep(\'' + id + '\',\'accept\')">Accepted</button>');
  if (j.status === 'accepted') steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-enroute" onclick="diStep(\'' + id + '\',\'en-route\')">On the way</button>');
  if (j.status === 'en_route') steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-start" onclick="diStep(\'' + id + '\',\'start\')">Started on site</button>');
  if (j.status === 'in_progress') {
    steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-proof" onclick="diProof(\'' + id + '\')">Add a photo</button>');
    steps.push('<button class="btn btn-primary btn-sm" data-ops="dispatch-complete" onclick="diStep(\'' + id + '\',\'complete\')">Work is done</button>');
  }
  if (['booked', 'assigned', 'accepted', 'en_route', 'in_progress'].indexOf(j.status) >= 0) {
    steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-cancel" onclick="diCancel(\'' + id + '\')">Cancel job</button>');
  }
  if (j.status === 'done') {
    steps.push('<button class="btn btn-secondary btn-sm" data-ops="dispatch-settle" onclick="diSettle(\'' + id + '\',false)">Record what we owe</button>');
    steps.push('<button class="btn btn-primary btn-sm" data-ops="dispatch-paid" onclick="diSettle(\'' + id + '\',true)">The money went out</button>');
  }
  const photoCount = ((j.proof || {}).photos || []).length;
  return '<div data-ops="dispatch-job-row" data-id="' + id + '" data-status="' + escapeHtmlAttr(j.status) + '" style="padding:10px 0;border-bottom:1px solid var(--border,#eee)">' +
    '<div style="display:flex;justify-content:space-between;gap:12px;flex-wrap:wrap">' +
      '<div><b>' + escapeHtml((j.customer || {}).name || 'Customer') + '</b>' +
        (j.niche ? ' <span style="color:var(--text-secondary)">· ' + escapeHtml(j.niche) + '</span>' : '') +
        '<div style="font-size:12px;color:var(--text-secondary)">' +
          diColour(j) + ' · Booking ' + escapeHtml(j.booking_id) +
          (j.scheduled_at ? ' · ' + escapeHtml(diWhen(j.scheduled_at)) : '') +
          (j.subcontractor_id ? ' · ' + escapeHtml(diSubName(j.subcontractor_id)) : '') +
          ' · ' + photoCount + ' photo' + (photoCount === 1 ? '' : 's') +
          (j.accept_by ? ' · accept by ' + escapeHtml(diWhen(j.accept_by)) : '') +
          ((j.window_start || j.window_end) ? ' · window ' + escapeHtml(diWhen(j.window_start)) + '–' + escapeHtml(diWhen(j.window_end)) : '') +
          (j.start_gps_flagged ? ' · <b style="color:#ef4444">started ' + escapeHtml(String(j.start_gps_miles)) + ' mi away</b>' : (j.start_gps_miles != null ? ' · started ' + escapeHtml(String(j.start_gps_miles)) + ' mi away' : '')) +
          (j.payout ? ' · payout ' + escapeHtml(j.payout.status) + ' (' + escapeHtml(String((j.payout.amount_cents || 0) / 100)) + ')' : '') +
          ((j.checklist || []).length ? ' · checklist ' + (j.checklist.length - (j.open_checklist_items || 0)) + '/' + j.checklist.length : '') +
          (j.signoff_at ? (' · customer ' + (j.signoff_problem ? 'REPORTED A PROBLEM' : 'signed off') + (j.signoff_rating ? ' ' + j.signoff_rating + '/5' : '')) : '') +
          (j.signoff_deadline && !j.signoff_at && j.status === 'done' ? ' · auto-pays ' + escapeHtml(diWhen(j.signoff_deadline)) : '') +
          (j.released_by === 'auto_72h' ? ' · paid automatically after 72h' : '') +
        '</div></div>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        (j.portal_token ? '<a class="btn btn-secondary btn-sm" data-ops="dispatch-portal-link" target="_blank" rel="noopener" href="/portal-dispatch.html#token=' + encodeURIComponent(j.portal_token) + '">Subcontractor link</a>' : '') +
        (j.signoff_token ? '<a class="btn btn-secondary btn-sm" data-ops="dispatch-signoff-link" target="_blank" rel="noopener" href="/signoff-dispatch.html#token=' + encodeURIComponent(j.signoff_token) + '">Customer sign-off link</a>' : '') +
        steps.join('') + '</div>' +
    '</div></div>';
}

async function diToggle(on) {
  try {
    const res = await API.put('/dispatch/settings', { enabled: !!on });
    DI_SETTINGS = res.settings || {};
    DI_MSG = on ? 'Dispatch is ON for this account.' : 'Dispatch is OFF. Job doors now answer that it is not switched on yet.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'The switch did not save'; dispatchRender(); }
}

async function diSaveMinutes() {
  const v = parseInt((document.getElementById('diAcceptMinutes') || {}).value || '60', 10);
  const g = parseFloat((document.getElementById('diGpsTol') || {}).value || '0.2');
  try {
    const res = await API.put('/dispatch/settings', { accept_minutes: v, gps_tolerance_miles: g });
    DI_SETTINGS = res.settings || {};
    DI_MSG = 'Saved: ' + (res.settings || {}).accept_minutes + ' minutes to accept, and a start more than ' + (res.settings || {}).gps_tolerance_miles + ' miles away is flagged.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'That deadline was not accepted'; dispatchRender(); }
}

async function diAddSub() {
  try {
    const res = await API.post('/dispatch/contractors', {
      name: (DI_SUB_FORM.name || '').trim(),
      email: (DI_SUB_FORM.email || '').trim(),
      phone: (DI_SUB_FORM.phone || '').trim(),
      niches: (DI_SUB_FORM.niches || '').split(',').map(function (n) { return n.trim(); }).filter(function (n) { return n; }),
    });
    DI_MSG = 'Added ' + ((res.contractor || {}).name || 'the subcontractor') + '.';
    DI_SUB_FORM = { name: '', email: '', phone: '', niches: '' };
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'The subcontractor was not added'; dispatchRender(); }
}

async function diCreateJob() {
  const body = {
    booking_id: (DI_FORM.booking_id || '').trim(),
    customer: { name: (DI_FORM.customer_name || '').trim(), phone: (DI_FORM.customer_phone || '').trim() },
    niche: (DI_FORM.niche || '').trim(),
  };
  try {
    const res = await API.post('/dispatch/jobs', body);
    DI_MSG = res.created ? 'Job added for booking ' + body.booking_id + '.' : 'That booking already had a job — opened the one that exists.';
    DI_FORM = { booking_id: '', customer_name: '', customer_phone: '', niche: '', scheduled_at: '' };
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'The job was not added'; dispatchRender(); }
}

async function diStep(id, step) {
  try {
    let body = null;
    if (step === 'assign') {
      const sel = document.getElementById('diAssign_' + id);
      body = { subcontractor_id: sel ? sel.value : '' };
    }
    if (step === 'start') body = { gps: null };
    const res = body ? await API.post('/dispatch/jobs/' + id + '/' + step, body) : await API.post('/dispatch/jobs/' + id + '/' + step, {});
    const st = ((res.job || {}).status) || '';
    DI_MSG = 'Job moved to ' + st + (st === 'done' ? ' — remember, done is not paid yet.' : '.');
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'That move was refused'; dispatchRender(); }
}

async function diOfferAll(id) {
  if (typeof confirm === 'function' && !confirm('Offer this job to every subcontractor who does this work? The first to accept gets it and the others are closed out.')) return;
  try {
    const res = await API.post('/dispatch/jobs/' + id + '/offer-to-all', {});
    DI_MSG = 'Offered to ' + ((res.offers || []).length) + ' subcontractor(s) for ' + (res.minutes || 60) + ' minutes — the first to accept gets the job.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'That offer could not be sent'; dispatchRender(); }
}

async function diCancel(id) {
  if (typeof confirm === 'function' && !confirm('Cancel this job? The subcontractor\'s link stops working straight away.')) return;
  try {
    const res = await API.post('/dispatch/jobs/' + id + '/cancel', {});
    DI_MSG = 'Job cancelled — the subcontractor\'s link no longer works.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'That job could not be cancelled'; dispatchRender(); }
}

async function diProof(id) {
  const url = (typeof prompt === 'function') ? prompt('Link to the photo of the work (before / after):') : '';
  if (!url) return;
  try {
    const res = await API.post('/dispatch/jobs/' + id + '/proof', { photo_url: url });
    DI_MSG = 'Added ' + (res.added || 1) + ' photo. The job can now be marked done.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'The photo was not saved'; dispatchRender(); }
}

async function diSettle(id, confirmed) {
  let amount = null;
  if (!confirmed) {
    const raw = (typeof prompt === 'function') ? prompt('What does this job pay the subcontractor, in dollars? (for example 120)') : '';
    if (!raw) return;
    amount = Math.round(parseFloat(raw) * 100);
    if (isNaN(amount)) { DI_MSG = 'That amount was not a number.'; dispatchRender(); return; }
  }
  try {
    const body = confirmed ? { confirmed: true } : { amount_cents: amount };
    const res = await API.post('/dispatch/jobs/' + id + '/payout/settle', body);
    DI_MSG = confirmed
      ? 'The payout is confirmed — the job is now PAID.'
      : 'Payout recorded as pending. The job stays completed until you confirm the money went out.';
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'That payout step was refused'; dispatchRender(); }
}

TAB_RENDERERS['dispatch'] = dispatchShell;
TAB_LOADERS['dispatch'] = dispatchLoad;
