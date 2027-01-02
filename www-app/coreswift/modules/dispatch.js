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
let DI_FORM = { booking_id: '', customer_name: '', customer_phone: '', niche: '', scheduled_at: '', prepaid: '' };
let DI_SUB_FORM = { name: '', email: '', phone: '', niches: '', cities: '' };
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
      // THE PRICE CALCULATOR: this workspace's calendars and the pricing mode each one carries.
      try {
        const pres = await API.get('/dispatch/pricing');
        DI_PRICING = pres.calendars || [];
        if (DI_PRICING.length && !DI_PRICE_DRAFT) {
          const c0 = DI_PRICING.filter(function (c) { return c.id === DI_PRICE_CAL; })[0] || DI_PRICING[0];
          DI_PRICE_CAL = c0.id;
          DI_PRICE_MODE = c0.configured ? c0.mode : DI_PRICE_MODE;
          DI_PRICE_DRAFT = diDraftFromConfig(DI_PRICE_MODE, c0.config);
        }
      } catch (e) { DI_PRICING = []; }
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
      '<label style="font-size:12px;color:var(--text-secondary)">Payment before work<br>' +
        '<span style="display:inline-flex;gap:6px;align-items:center"><input id="diPrepayReq" data-ops="dispatch-prepay-required" type="checkbox"' + (st.prepay_required ? ' checked' : '') + '> must be prepaid</span></label>' +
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
              ((s.niches || []).length ? ' · ' + escapeHtml((s.niches || []).join(', ')) : '') +
              ((s.service_cities || []).length ? ' · serves ' + escapeHtml((s.service_cities || []).join(', ')) : ' · serves everywhere') + '</div>';
          }).join('') + '</div>'
        : '<p style="margin:0 0 10px;color:var(--text-secondary)">Nobody yet — add the first subcontractor so work can be sent to them.</p>') +
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Name<br><input id="diSubName" data-ops="dispatch-sub-name" value="' + escapeHtmlAttr(DI_SUB_FORM.name) + '" oninput="DI_SUB_FORM.name=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Email<br><input id="diSubEmail" data-ops="dispatch-sub-email" value="' + escapeHtmlAttr(DI_SUB_FORM.email) + '" oninput="DI_SUB_FORM.email=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Phone<br><input id="diSubPhone" data-ops="dispatch-sub-phone" value="' + escapeHtmlAttr(DI_SUB_FORM.phone) + '" oninput="DI_SUB_FORM.phone=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">What they work on<br><input id="diSubNiches" data-ops="dispatch-sub-niches" placeholder="plumbing, appliance repair" value="' + escapeHtmlAttr(DI_SUB_FORM.niches) + '" oninput="DI_SUB_FORM.niches=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Cities they serve (blank = everywhere)<br><input id="diSubCities" data-ops="dispatch-sub-cities" placeholder="Miami, Hialeah" value="' + escapeHtmlAttr(DI_SUB_FORM.cities || '') + '" oninput="DI_SUB_FORM.cities=this.value"></label>' +
        '<button class="btn btn-primary btn-sm" data-ops="dispatch-sub-add" onclick="diAddSub()">Add subcontractor</button>' +
      '</div>');

    // ADD A JOB
    html += card('➕ Add a job',
      '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
        '<label style="font-size:12px;color:var(--text-secondary)">Booking reference<br><input id="diBookingId" data-ops="dispatch-job-booking" placeholder="the booking this job is for" value="' + escapeHtmlAttr(DI_FORM.booking_id) + '" oninput="DI_FORM.booking_id=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Customer<br><input id="diCustName" data-ops="dispatch-job-customer" value="' + escapeHtmlAttr(DI_FORM.customer_name) + '" oninput="DI_FORM.customer_name=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Phone<br><input id="diCustPhone" data-ops="dispatch-job-phone" value="' + escapeHtmlAttr(DI_FORM.customer_phone) + '" oninput="DI_FORM.customer_phone=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Work type<br><input id="diNiche" data-ops="dispatch-job-niche" value="' + escapeHtmlAttr(DI_FORM.niche) + '" oninput="DI_FORM.niche=this.value"></label>' +
        '<label style="font-size:12px;color:var(--text-secondary)">Customer already paid $ (optional)<br><input id="diJobPrepaid" data-ops="dispatch-job-prepaid" value="' + escapeHtmlAttr(DI_FORM.prepaid || '') + '" oninput="DI_FORM.prepaid=this.value" style="width:110px"></label>' +
        '<button class="btn btn-primary btn-sm" data-ops="dispatch-job-add" onclick="diCreateJob()">Add the job</button>' +
      '</div>' +
      '<p style="margin:8px 0 0;font-size:12px;color:var(--text-secondary)">Adding the same booking reference twice never makes a second job — you get the one that already exists. The subcontractor\'s link lasts until 7 days after the job\'s own date, and dies at once if you cancel the job or give it to somebody else.</p>');

    // THE PRICE CALCULATOR — per calendar, chosen by the owner
    html += diPricingCard();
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
          (j.price_cents != null ? ' · customer price $' + (j.price_cents / 100).toFixed(2) : '') +
          (j.prepaid ? ' · <b>prepaid $' + ((j.prepaid_cents || 0) / 100).toFixed(2) + '</b>' : '') +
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
  const prepay = !!((document.getElementById('diPrepayReq') || {}).checked);
  try {
    const res = await API.put('/dispatch/settings', { accept_minutes: v, gps_tolerance_miles: g, prepay_required: prepay });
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
      service_cities: (DI_SUB_FORM.cities || '').split(',').map(function (n) { return n.trim(); }).filter(function (n) { return n; }),
    });
    DI_MSG = 'Added ' + ((res.contractor || {}).name || 'the subcontractor') + '.';
    DI_SUB_FORM = { name: '', email: '', phone: '', niches: '', cities: '' };
    await dispatchLoad();
  } catch (e) { DI_MSG = e.message || 'The subcontractor was not added'; dispatchRender(); }
}

async function diCreateJob() {
  const body = {
    booking_id: (DI_FORM.booking_id || '').trim(),
    customer: { name: (DI_FORM.customer_name || '').trim(), phone: (DI_FORM.customer_phone || '').trim() },
    niche: (DI_FORM.niche || '').trim(),
  };
  if (diCents(DI_FORM.prepaid) > 0) { body.prepaid = true; body.prepaid_cents = diCents(DI_FORM.prepaid); }
  try {
    const res = await API.post('/dispatch/jobs', body);
    DI_MSG = res.created ? 'Job added for booking ' + body.booking_id + '.' : 'That booking already had a job — opened the one that exists.';
    DI_FORM = { booking_id: '', customer_name: '', customer_phone: '', niche: '', scheduled_at: '', prepaid: '' };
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
    // "On the way" gets its own path-shaped literal (the rest keep the step variable) so the
    // ui-coverage watch reads POST /api/dispatch/jobs/:id/en-route as a real console call site.
    const stepUrl = step === 'en-route'
      ? `/dispatch/jobs/${encodeURIComponent(id)}/en-route`
      : `/dispatch/jobs/${encodeURIComponent(id)}/${step}`;
    const res = body ? await API.post(stepUrl, body) : await API.post(stepUrl, {});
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

// ─────────────────────────────────────────────────────────────────────────────
// THE PRICE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31)
//
// One pricing mode per booking calendar, chosen here by the owner: fixed bands, computed
// (base + per unit + extras), or bundles. The owner edits the numbers; the PRICE is always
// worked out by the server (POST .../quote), and the same arithmetic re-checks any job that
// arrives with a quoted amount.
// ─────────────────────────────────────────────────────────────────────────────

let DI_PRICING = [];
let DI_PRICE_CAL = '';
let DI_PRICE_MODE = 'fixed_bands';
let DI_PRICE_DRAFT = null;
let DI_PRICE_TEST = { qty: '3', addons: [], bundle: '' };
let DI_PRICE_RESULT = null;
let DI_PRICE_MSG = '';

const DI_PRICE_MODES = [
  { key: 'fixed_bands', label: 'Fixed bands', hint: 'A price for each size — 1-2 rooms $99, 3-5 rooms $149, 6 or more $199.' },
  { key: 'computed', label: 'Computed', hint: 'A base price plus a rate per unit, with optional extras — $49 + $25 a room, inside the fridge $15.' },
  { key: 'bundles', label: 'Bundles', hint: 'A fixed-price package list the customer chooses from — Standard $129, Deep $249.' }
];

function diSlug(s) {
  return String(s || '').toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_+|_+$/g, '');
}
function diCents(v) {
  const n = parseFloat(String(v == null ? '' : v).replace(/[^0-9.\-]/g, ''));
  return isNaN(n) ? 0 : Math.round(n * 100);
}
function diDollarsStr(cents) {
  return cents == null ? '' : String(Math.round(cents) / 100);
}

function diEmptyDraft(mode) {
  return {
    question: mode === 'bundles' ? 'Which package?' : 'How many rooms?',
    unit: 'rooms',
    min: '1',
    max: '',
    bands: [{ min: '1', max: '2', price: '99' }],
    base: '0',
    per_unit: '25',
    addons: [],
    bundles: [{ label: 'Standard', price: '129' }]
  };
}

function diDraftFromConfig(mode, config) {
  const d = diEmptyDraft(mode);
  if (!config) return d;
  if (mode === 'fixed_bands') {
    d.question = config.question || d.question;
    d.unit = config.unit || d.unit;
    d.min = String(config.min != null ? config.min : 1);
    d.max = config.max != null ? String(config.max) : '';
    d.bands = (config.bands || []).map(function (b) {
      return { min: String(b.min), max: (b.max == null ? '' : String(b.max)), price: diDollarsStr(b.price_cents) };
    });
  } else if (mode === 'computed') {
    d.question = config.question || d.question;
    d.unit = config.unit || d.unit;
    d.min = String(config.min != null ? config.min : 1);
    d.max = config.max != null ? String(config.max) : '';
    d.base = diDollarsStr(config.base_cents || 0);
    d.per_unit = diDollarsStr(config.per_unit_cents || 0);
    d.addons = (config.addons || []).map(function (a) {
      return { label: a.label, price: diDollarsStr(a.price_cents) };
    });
  } else {
    d.question = config.question || d.question;
    d.bundles = (config.bundles || []).map(function (b) {
      return { label: b.label, price: diDollarsStr(b.price_cents) };
    });
  }
  return d;
}

function diConfigFromDraft() {
  const d = DI_PRICE_DRAFT || diEmptyDraft(DI_PRICE_MODE);
  const num = function (v, dflt) { const n = parseInt(v, 10); return isNaN(n) ? dflt : n; };
  const maxv = (d.max === '' || d.max == null) ? null : num(d.max, null);
  if (DI_PRICE_MODE === 'fixed_bands') {
    return {
      question: d.question, unit: d.unit, min: num(d.min, 1), max: maxv,
      bands: (d.bands || []).map(function (b) {
        return { min: num(b.min, 0), max: (b.max === '' || b.max == null) ? null : num(b.max, null), price_cents: diCents(b.price) };
      })
    };
  }
  if (DI_PRICE_MODE === 'computed') {
    return {
      question: d.question, unit: d.unit, min: num(d.min, 1), max: maxv,
      base_cents: diCents(d.base), per_unit_cents: diCents(d.per_unit),
      addons: (d.addons || []).map(function (a) { return { key: diSlug(a.label), label: a.label, price_cents: diCents(a.price) }; })
    };
  }
  return {
    question: d.question,
    bundles: (d.bundles || []).map(function (b) { return { key: diSlug(b.label), label: b.label, price_cents: diCents(b.price) }; })
  };
}

function diPriceHint(mode) {
  const m = DI_PRICE_MODES.filter(function (x) { return x.key === mode; })[0];
  return m ? m.hint : '';
}

function diPricingCard() {
  if (!DI_PRICING || !DI_PRICING.length) {
    return card('💰 Price calculator', '<p style="margin:0;color:var(--text-secondary)">No booking calendars yet — a price calculator lives on a booking calendar, so create one first.</p>');
  }
  const cal = DI_PRICING.filter(function (c) { return c.id === DI_PRICE_CAL; })[0] || DI_PRICING[0];
  if (!DI_PRICE_DRAFT) DI_PRICE_DRAFT = diDraftFromConfig(DI_PRICE_MODE, cal.config);
  const d = DI_PRICE_DRAFT;
  const inp = function (id, ops, val, extra) {
    return '<input id="' + id + '" data-ops="' + ops + '" value="' + escapeHtmlAttr(String(val)) + '" ' + (extra || '') + ' style="width:110px">';
  };
  let html = '<div data-ops="dispatch-pricing" style="display:flex;gap:12px;flex-wrap:wrap;align-items:flex-end;margin-bottom:10px">' +
    '<label style="font-size:12px;color:var(--text-secondary)">Booking calendar<br><select id="diPriceCal" data-ops="dispatch-pricing-calendar" onchange="diPickPricingCalendar(this.value)">' +
    DI_PRICING.map(function (c) {
      return '<option value="' + escapeHtmlAttr(c.id) + '"' + (c.id === cal.id ? ' selected' : '') + '>' + escapeHtml(c.name) + (c.configured ? ' — ' + escapeHtml(c.mode) : ' — no calculator') + '</option>';
    }).join('') + '</select></label>' +
    '<label style="font-size:12px;color:var(--text-secondary)">How it prices<br><select id="diPriceMode" data-ops="dispatch-pricing-mode" onchange="diPickPricingMode(this.value)">' +
    DI_PRICE_MODES.map(function (m) {
      return '<option value="' + m.key + '"' + (m.key === DI_PRICE_MODE ? ' selected' : '') + '>' + escapeHtml(m.label) + '</option>';
    }).join('') + '</select></label>' +
    '</div>' +
    '<p style="margin:0 0 10px;font-size:13px;color:var(--text-secondary)">' + escapeHtml(diPriceHint(DI_PRICE_MODE)) + '</p>';

  if (DI_PRICE_MSG) {
    html += '<p data-ops="dispatch-pricing-message" style="margin:0 0 10px">' + escapeHtml(DI_PRICE_MSG) + '</p>';
  }

  // THE QUESTIONS THE OWNER WRITES
  html += '<div style="display:flex;gap:12px;flex-wrap:wrap;align-items:flex-end;margin-bottom:10px">' +
    '<label style="font-size:12px;color:var(--text-secondary)">The question the customer answers<br>' + inp('diPriceQuestion', 'dispatch-pricing-question', d.question, 'oninput="DI_PRICE_DRAFT.question=this.value"') + '</label>';
  if (DI_PRICE_MODE !== 'bundles') {
    html += '<label style="font-size:12px;color:var(--text-secondary)">Unit (rooms, hours…)<br>' + inp('diPriceUnit', 'dispatch-pricing-unit', d.unit, 'oninput="DI_PRICE_DRAFT.unit=this.value"') + '</label>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Smallest size<br>' + inp('diPriceMin', 'dispatch-pricing-min', d.min, 'type="number" oninput="DI_PRICE_DRAFT.min=this.value"') + '</label>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Largest (blank = no limit)<br>' + inp('diPriceMax', 'dispatch-pricing-max', d.max, 'type="number" oninput="DI_PRICE_DRAFT.max=this.value"') + '</label>';
  }
  html += '</div>';

  if (DI_PRICE_MODE === 'fixed_bands') {
    html += '<table style="width:100%;border-collapse:collapse" data-ops="dispatch-pricing-bands"><tbody>' +
      (d.bands || []).map(function (b, i) {
        return '<tr><td style="padding:4px 6px 4px 0;font-size:13px">from</td>' +
          '<td>' + inp('diBandMin' + i, 'dispatch-pricing-band-min', b.min, 'type="number" oninput="DI_PRICE_DRAFT.bands[' + i + '].min=this.value"') + '</td>' +
          '<td style="padding:0 6px;font-size:13px">to</td>' +
          '<td>' + inp('diBandMax' + i, 'dispatch-pricing-band-max', b.max, 'type="number" placeholder="and up" oninput="DI_PRICE_DRAFT.bands[' + i + '].max=this.value"') + '</td>' +
          '<td style="padding:0 6px;font-size:13px">costs $</td>' +
          '<td>' + inp('diBandPrice' + i, 'dispatch-pricing-band-price', b.price, 'oninput="DI_PRICE_DRAFT.bands[' + i + '].price=this.value"') + '</td>' +
          '<td style="padding-left:8px"><button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-band-remove" onclick="diRemoveBand(' + i + ')">Remove</button></td></tr>';
      }).join('') + '</tbody></table>' +
      '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-band-add" onclick="diAddBand()">Add a band</button>';
  } else if (DI_PRICE_MODE === 'computed') {
    html += '<div style="display:flex;gap:12px;flex-wrap:wrap;align-items:flex-end;margin-bottom:10px">' +
      '<label style="font-size:12px;color:var(--text-secondary)">Base price $<br>' + inp('diPriceBase', 'dispatch-pricing-base', d.base, 'oninput="DI_PRICE_DRAFT.base=this.value"') + '</label>' +
      '<label style="font-size:12px;color:var(--text-secondary)">Price per unit $<br>' + inp('diPricePerUnit', 'dispatch-pricing-per-unit', d.per_unit, 'oninput="DI_PRICE_DRAFT.per_unit=this.value"') + '</label>' +
      '</div>' +
      '<div data-ops="dispatch-pricing-addons"><div style="font-size:12px;color:var(--text-secondary);margin-bottom:4px">Extras the customer can add</div>' +
      (d.addons || []).map(function (a, i) {
        return '<div style="display:flex;gap:8px;align-items:flex-end;margin-bottom:6px">' +
          '<label style="font-size:12px;color:var(--text-secondary)">Extra<br><input id="diAddonLabel' + i + '" data-ops="dispatch-pricing-addon-label" value="' + escapeHtmlAttr(a.label) + '" oninput="DI_PRICE_DRAFT.addons[' + i + '].label=this.value" style="width:200px"></label>' +
          '<label style="font-size:12px;color:var(--text-secondary)">$<br>' + inp('diAddonPrice' + i, 'dispatch-pricing-addon-price', a.price, 'oninput="DI_PRICE_DRAFT.addons[' + i + '].price=this.value"') + '</label>' +
          '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-addon-remove" onclick="diRemoveAddon(' + i + ')">Remove</button></div>';
      }).join('') + '</div>' +
      '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-addon-add" onclick="diAddAddon()">Add an extra</button>';
  } else {
    html += '<div data-ops="dispatch-pricing-bundles">' +
      (d.bundles || []).map(function (b, i) {
        return '<div style="display:flex;gap:8px;align-items:flex-end;margin-bottom:6px">' +
          '<label style="font-size:12px;color:var(--text-secondary)">Package<br><input id="diBundleLabel' + i + '" data-ops="dispatch-pricing-bundle-label" value="' + escapeHtmlAttr(b.label) + '" oninput="DI_PRICE_DRAFT.bundles[' + i + '].label=this.value" style="width:200px"></label>' +
          '<label style="font-size:12px;color:var(--text-secondary)">$<br>' + inp('diBundlePrice' + i, 'dispatch-pricing-bundle-price', b.price, 'oninput="DI_PRICE_DRAFT.bundles[' + i + '].price=this.value"') + '</label>' +
          '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-bundle-remove" onclick="diRemoveBundle(' + i + ')">Remove</button></div>';
      }).join('') + '</div>' +
      '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-bundle-add" onclick="diAddBundle()">Add a package</button>';
  }

  html += '<div style="margin-top:12px;display:flex;gap:8px;flex-wrap:wrap">' +
    '<button class="btn btn-primary btn-sm" data-ops="dispatch-pricing-save" onclick="diSavePricing()">Save this calculator</button>' +
    (cal.configured ? '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-clear" onclick="diClearPricing()">Turn it off for this calendar</button>' : '') +
    '</div>';

  // TEST IT — the price comes back from the SERVER, never from the browser
  html += '<div style="margin-top:14px;padding-top:12px;border-top:1px solid var(--border,#eee)" data-ops="dispatch-pricing-test">' +
    '<div style="font-size:12px;color:var(--text-secondary);margin-bottom:6px">Try it — the price is worked out by the server</div>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">';
  if (DI_PRICE_MODE === 'bundles') {
    html += '<label style="font-size:12px;color:var(--text-secondary)">Package<br><select id="diPriceTestBundle" data-ops="dispatch-pricing-test-bundle" onchange="DI_PRICE_TEST.bundle=this.value">' +
      (d.bundles || []).map(function (b) {
        return '<option value="' + escapeHtmlAttr(diSlug(b.label)) + '"' + (DI_PRICE_TEST.bundle === diSlug(b.label) ? ' selected' : '') + '>' + escapeHtml(b.label) + '</option>';
      }).join('') + '</select></label>';
  } else {
    html += '<label style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(d.unit || 'quantity') + '<br>' + inp('diPriceTestQty', 'dispatch-pricing-test-qty', DI_PRICE_TEST.qty, 'type="number" oninput="DI_PRICE_TEST.qty=this.value"') + '</label>';
  }
  if (DI_PRICE_MODE === 'computed' && (d.addons || []).length) {
    html += '<div style="display:flex;gap:12px;flex-wrap:wrap">' + (d.addons || []).map(function (a) {
      const key = diSlug(a.label);
      const on = (DI_PRICE_TEST.addons || []).indexOf(key) >= 0;
      return '<label style="font-size:12px"><input type="checkbox" data-ops="dispatch-pricing-test-addon" value="' + escapeHtmlAttr(key) + '"' + (on ? ' checked' : '') + ' onchange="diTestAddon(this)"> ' + escapeHtml(a.label) + '</label>';
    }).join('') + '</div>';
  }
  html += '<button class="btn btn-secondary btn-sm" data-ops="dispatch-pricing-test-run" onclick="diTestPricing()">Show the price</button></div>';
  if (DI_PRICE_RESULT) {
    html += '<div data-ops="dispatch-pricing-result" style="margin-top:8px"><b>' + escapeHtml(DI_PRICE_RESULT.label || '') + '</b>' +
      ((DI_PRICE_RESULT.breakdown || []).length
        ? '<ul style="margin:6px 0 0;padding-left:18px;font-size:13px">' + DI_PRICE_RESULT.breakdown.map(function (l) {
            return '<li>' + escapeHtml(l.label) + ' — $' + (Math.round((l.cents || 0)) / 100).toFixed(2) + '</li>';
          }).join('') + '</ul>'
        : '') + '</div>';
  }
  html += '</div>';
  return card('💰 Price calculator — what a job costs', html);
}

async function diPickPricingCalendar(id) {
  DI_PRICE_CAL = id;
  DI_PRICE_RESULT = null;
  DI_PRICE_MSG = '';
  const found = DI_PRICING.filter(function (c) { return c.id === id; })[0];
  if (found && found.configured) {
    DI_PRICE_MODE = found.mode;
    DI_PRICE_DRAFT = diDraftFromConfig(found.mode, found.config);
  } else {
    DI_PRICE_DRAFT = diEmptyDraft(DI_PRICE_MODE);
  }
  dispatchRender();
}

function diPickPricingMode(mode) {
  DI_PRICE_MODE = mode;
  DI_PRICE_DRAFT = diEmptyDraft(mode);
  DI_PRICE_RESULT = null;
  DI_PRICE_MSG = '';
  dispatchRender();
}

function diAddBand() {
  DI_PRICE_DRAFT.bands = (DI_PRICE_DRAFT.bands || []).concat([{ min: '', max: '', price: '' }]);
  dispatchRender();
}
function diRemoveBand(i) {
  DI_PRICE_DRAFT.bands.splice(i, 1);
  dispatchRender();
}
function diAddAddon() {
  DI_PRICE_DRAFT.addons = (DI_PRICE_DRAFT.addons || []).concat([{ label: '', price: '' }]);
  dispatchRender();
}
function diRemoveAddon(i) {
  DI_PRICE_DRAFT.addons.splice(i, 1);
  dispatchRender();
}
function diAddBundle() {
  DI_PRICE_DRAFT.bundles = (DI_PRICE_DRAFT.bundles || []).concat([{ label: '', price: '' }]);
  dispatchRender();
}
function diRemoveBundle(i) {
  DI_PRICE_DRAFT.bundles.splice(i, 1);
  dispatchRender();
}
function diTestAddon(el) {
  const key = el.value;
  const list = (DI_PRICE_TEST.addons || []).filter(function (k) { return k !== key; });
  if (el.checked) list.push(key);
  DI_PRICE_TEST.addons = list;
}

async function diSavePricing() {
  const cal = DI_PRICING.filter(function (c) { return c.id === DI_PRICE_CAL; })[0] || DI_PRICING[0];
  if (!cal) return;
  try {
    const res = await API.put('/dispatch/pricing/' + cal.id, { mode: DI_PRICE_MODE, config: diConfigFromDraft() });
    DI_PRICE_MSG = 'Saved. This calendar now prices a job with ' + DI_PRICE_MODE.replace('_', ' ') + '.';
    DI_PRICE_RESULT = null;
    const pres = await API.get('/dispatch/pricing');
    DI_PRICING = pres.calendars || DI_PRICING;
    DI_PRICE_DRAFT = diDraftFromConfig(res.mode, res.config);
    DI_PRICE_MODE = res.mode;
    dispatchRender();
  } catch (e) {
    DI_PRICE_MSG = 'Not saved: ' + (e.message || 'the calculator refused those numbers');
    dispatchRender();
  }
}

async function diClearPricing() {
  const cal = DI_PRICING.filter(function (c) { return c.id === DI_PRICE_CAL; })[0];
  if (!cal) return;
  try {
    await API.del('/dispatch/pricing/' + cal.id);
    DI_PRICE_MSG = 'Turned off — this calendar no longer offers an instant price.';
    DI_PRICE_RESULT = null;
    const pres = await API.get('/dispatch/pricing');
    DI_PRICING = pres.calendars || DI_PRICING;
    DI_PRICE_DRAFT = diEmptyDraft(DI_PRICE_MODE);
    dispatchRender();
  } catch (e) {
    DI_PRICE_MSG = 'Not changed: ' + (e.message || 'that could not be turned off');
    dispatchRender();
  }
}

async function diTestPricing() {
  const cal = DI_PRICING.filter(function (c) { return c.id === DI_PRICE_CAL; })[0] || DI_PRICING[0];
  if (!cal) return;
  const answers = {};
  if (DI_PRICE_MODE === 'bundles') {
    const sel = document.getElementById('diPriceTestBundle');
    answers.bundle = (sel && sel.value) || DI_PRICE_TEST.bundle || '';
  } else {
    answers.quantity = parseInt(DI_PRICE_TEST.qty, 10);
    if (DI_PRICE_MODE === 'computed') answers.addons = DI_PRICE_TEST.addons || [];
  }
  try {
    const res = await API.post('/dispatch/pricing/' + cal.id + '/quote', { answers: answers });
    DI_PRICE_RESULT = res;
    DI_PRICE_MSG = '';
  } catch (e) {
    DI_PRICE_RESULT = null;
    DI_PRICE_MSG = e.message || 'The calculator could not price that';
  }
  dispatchRender();
}
