/* CoreSwift console module: calendar-options (CARD 21, kanban t_92ce4d0a)
 *
 * The screen for the calendar add-on (coreswift-calendar-options). It sits beside Booking because it
 * extends the SAME calendars — nothing here replaces them: a calendar with no staff and no services
 * behaves exactly as before.
 *
 * Six things an owner sets here, in plain English:
 *   - Options        who gets the booking (off / round robin / a whole team together), the service
 *                    menu switch, repeating visits, seats for one booking, and service-area routing.
 *   - Staff          the people and subcontractors who work this calendar, with their own hours and
 *                    the ZIP codes / states / area they cover. Nobody who covers the address = the
 *                    request waits in the dispatch queue for the owner.
 *   - Service menu   several services on one calendar, each with its own length, price and buffers.
 *   - Dispatch queue requests nobody covered or nobody was free for, to assign or close.
 *   - Connect your   account API keys for a customer's own app, signed webhooks with retries and a
 *     app            delivery log, and iCal feed links for Google / Apple Calendar.
 *
 * Every control here calls the same API door the console and the docs name:
 * /api/calendar-options/... (signed in). The public booking page uses
 * /api/public/calendar-options/booking/:cal/... and a customer's own app uses
 * /api/v1/calendars + /api/v1/bookings with an account key (cswk_...).
 */

const CALOPT = {
  calendars: [],
  cal: null,
  options: null,
  staff: [],
  tenantStaff: [],
  services: [],
  dispatch: [],
  keys: [],
  hooks: [],
  hookDeliveries: {}, // endpoint id -> deliveries
  feeds: [],
  newKey: null,
  newSecret: null,
  newFeedPath: null,
  msg: '',
  err: '',
};

function coEsc(s) {
  return escapeHtml(String(s == null ? '' : s));
}

function coMoney(cents) {
  if (cents == null) return '—';
  if (cents === 0) return 'Free';
  return '$' + (Number(cents) / 100).toFixed(2);
}

function coWhen(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (isNaN(d.getTime())) return String(iso);
  return d.toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

function coDate(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (isNaN(d.getTime())) return String(iso);
  return d.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
}

// ── service areas, in plain English ──────────────────────────────────────────────────────────
function coAreaText(a) {
  if (!a || !a.type) return '';
  switch (a.type) {
    case 'nationwide': return 'Anywhere in the country';
    case 'zips': return 'ZIP codes: ' + ((a.zips || []).join(', ') || '—');
    case 'states': return 'States: ' + ((a.states || []).join(', ') || '—');
    case 'counties': return 'Counties: ' + ((a.counties || []).map(function (c) { return (c.county || '') + ' (' + (c.state || '') + ')'; }).join('; ') || '—');
    case 'radius': return 'Within ' + a.miles + ' miles of ' + a.lat + ', ' + a.lon;
    default: return JSON.stringify(a);
  }
}

function coAreasSummary(areas) {
  if (!areas || !areas.length) return 'Anywhere (no area set)';
  return areas.map(coAreaText).join(' · ');
}

// One line per rule: "nationwide", "331*" or "33101" (ZIP code or ZIP prefix), "FL" (state),
// "county:FL:Miami-Dade", "radius:25.76,-80.19,15" (miles from a point).
function coParseAreas(text) {
  const out = [];
  const zips = [];
  const states = [];
  String(text || '').split(/[\n,;]+/).map(function (x) { return x.trim(); }).filter(Boolean).forEach(function (tok) {
    const low = tok.toLowerCase();
    if (low === 'nationwide' || low === 'anywhere') { out.push({ type: 'nationwide' }); return; }
    if (/^(county:)/i.test(tok)) {
      const p = tok.split(':');
      if (p.length >= 3) {
        const state = p[1].trim().toUpperCase();
        const county = p.slice(2).join(':').trim();
        const existing = out.find(function (a) { return a.type === 'counties' && a.state === state; });
        if (existing) existing.counties.push({ state: state, county: county });
        else out.push({ type: 'counties', counties: [{ state: state, county: county }] });
      }
      return;
    }
    if (/^radius:/i.test(tok)) {
      const p = tok.split(':')[1].split(',');
      const lat = parseFloat(p[0]); const lon = parseFloat(p[1]); const miles = parseFloat(p[2]);
      if (!isNaN(lat) && !isNaN(lon) && !isNaN(miles)) out.push({ type: 'radius', lat: lat, lon: lon, miles: miles });
      return;
    }
    if (/^[A-Za-z]{2}$/.test(tok)) { states.push(tok.toUpperCase()); return; }
    if (/^[0-9]{3,5}\*?$/.test(tok)) { zips.push(tok); return; }
  });
  if (zips.length) out.unshift({ type: 'zips', zips: zips });
  if (states.length) out.unshift({ type: 'states', states: states });
  return out;
}

function coAreasInputText(areas) {
  const bits = [];
  (areas || []).forEach(function (a) {
    if (a.type === 'nationwide') bits.push('nationwide');
    else if (a.type === 'zips') (a.zips || []).forEach(function (z) { bits.push(z); });
    else if (a.type === 'states') (a.states || []).forEach(function (s) { bits.push(s); });
    else if (a.type === 'counties') (a.counties || []).forEach(function (c) { bits.push('county:' + c.state + ':' + c.county); });
    else if (a.type === 'radius') bits.push('radius:' + a.lat + ',' + a.lon + ',' + a.miles);
  });
  return bits.join('\n');
}

// ── hours, in plain English ──────────────────────────────────────────────────────────────────
const CALOPT_DAYS = [['mon', 'Mon'], ['tue', 'Tue'], ['wed', 'Wed'], ['thu', 'Thu'], ['fri', 'Fri'], ['sat', 'Sat'], ['sun', 'Sun']];

function coHoursSummary(h) {
  if (!h) return 'Uses the calendar\u2019s hours';
  const parts = [];
  CALOPT_DAYS.forEach(function (d) {
    const r = h[d[0]] || [];
    if (r.length) parts.push(d[1] + ' ' + r.map(function (x) { return x.start + '-' + x.end; }).join(', '));
  });
  return parts.length ? parts.join(' · ') : 'No hours set';
}

function coHoursFromForm() {
  const h = {};
  const days = [];
  CALOPT_DAYS.forEach(function (d) {
    const box = document.getElementById('coHr' + d[0]);
    if (box && box.checked) days.push(d[0]);
  });
  const from = (document.getElementById('coHrFrom') || {}).value || '09:00';
  const to = (document.getElementById('coHrTo') || {}).value || '17:00';
  if (days.length) {
    days.forEach(function (d) { h[d] = [{ start: from, end: to }]; });
    return h;
  }
  CALOPT_DAYS.forEach(function (d) { h[d[0]] = []; });
  return h;
}

function coDaysOf(h) {
  const days = {};
  CALOPT_DAYS.forEach(function (d) {
    const r = (h || {})[d[0]] || [];
    if (r.length) days[d[0]] = true;
  });
  return days;
}

// ── the shell ────────────────────────────────────────────────────────────────────────────────
function calendarOptionsShell() {
  return pageHeader(
    'Calendar options',
    'Round robin, a whole team together, repeating visits, a service menu, seats, service-area routing and your own app',
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'booking\')">📅 Calendars</button>'
  ) +
    '<p class="config-desc">These options sit on top of the calendars you already have — nothing here replaces them. A calendar with no staff and no services behaves exactly as it does today. Add the people who work a calendar and the ZIP codes they cover, and CoreSwift sends each booking to the right person; when nobody covers the address the request waits below in the queue for you.</p>' +
    (CALOPT.msg ? '<div class="alert alert-success" style="margin-bottom:10px">' + coEsc(CALOPT.msg) + '</div>' : '') +
    (CALOPT.err ? '<div class="alert alert-error" style="margin-bottom:10px">' + coEsc(CALOPT.err) + '</div>' : '') +
    '<div class="card" style="margin-bottom:14px"><label style="font-weight:600">Calendar</label>' +
    '<select id="coCalendar" class="form-input" onchange="coPickCalendar(this.value)"><option value="">Loading calendars…</option></select>' +
    '<p id="coCalLine" style="font-size:12px;color:var(--text-secondary);margin:6px 0 0"></p></div>' +
    '<div id="coBody"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>';
}

TAB_RENDERERS['calendar-options'] = calendarOptionsShell;

async function calendarOptionsLoad() {
  CALOPT.msg = ''; CALOPT.err = '';
  try {
    const cals = await API.get('/booking/calendars');
    CALOPT.calendars = Array.isArray(cals) ? cals : (cals.calendars || []);
  } catch (e) {
    CALOPT.err = 'Could not load your calendars: ' + e.message;
    coRender();
    return;
  }
  const sel = document.getElementById('coCalendar');
  if (!sel) return;
  if (!CALOPT.calendars.length) {
    sel.innerHTML = '<option value="">No booking calendars yet</option>';
    coRender();
    return;
  }
  const keep = CALOPT.cal && CALOPT.calendars.some(function (c) { return c.id === CALOPT.cal; }) ? CALOPT.cal : CALOPT.calendars[0].id;
  sel.innerHTML = CALOPT.calendars.map(function (c) {
    return '<option value="' + coEsc(c.id) + '"' + (c.id === keep ? ' selected' : '') + '>' + coEsc(c.name) + (c.kind ? ' — ' + coEsc(c.kind) : '') + '</option>';
  }).join('');
  await coPickCalendar(keep);
}

TAB_LOADERS['calendar-options'] = calendarOptionsLoad;

async function coPickCalendar(id) {
  CALOPT.cal = id || '';
  CALOPT.msg = ''; CALOPT.err = '';
  if (!CALOPT.cal) { coRender(); return; }
  const body = document.getElementById('coBody');
  if (body) body.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading…</div>';
  try {
    const res = await Promise.all([
      API.get('/calendar-options/calendars/' + CALOPT.cal + '/options'),
      API.get('/calendar-options/calendars/' + CALOPT.cal + '/staff'),
      API.get('/calendar-options/calendars/' + CALOPT.cal + '/services'),
      API.get('/calendar-options/calendars/' + CALOPT.cal + '/dispatch?all=true'),
      API.get('/calendar-options/staff'),
      API.get('/calendar-options/api-keys'),
      API.get('/calendar-options/webhooks'),
      API.get('/calendar-options/feeds'),
    ]);
    CALOPT.options = res[0];
    CALOPT.staff = res[1] || [];
    CALOPT.services = res[2] || [];
    CALOPT.dispatch = res[3] || [];
    CALOPT.tenantStaff = res[4] || [];
    CALOPT.keys = res[5] || [];
    CALOPT.hooks = res[6] || [];
    CALOPT.feeds = res[7] || [];
  } catch (e) {
    CALOPT.err = 'Could not load this calendar\u2019s options: ' + e.message;
  }
  coRender();
}

// ── rendering ────────────────────────────────────────────────────────────────────────────────
function coRender() {
  const body = document.getElementById('coBody');
  if (!body) return;
  const line = document.getElementById('coCalLine');
  const cal = CALOPT.calendars.find(function (c) { return c.id === CALOPT.cal; });
  if (line) {
    line.textContent = cal
      ? coEsc('Options apply to “' + cal.name + '”. A calendar with no staff and no services behaves exactly as it does today.')
      : '';
  }
  if (!CALOPT.cal && !CALOPT.calendars.length) {
    body.innerHTML = '<div class="card"><p style="margin:0">Create a booking calendar first (Booking → new calendar), then come back here to add staff, services and service areas.</p></div>';
    return;
  }
  if (!CALOPT.cal) { body.innerHTML = '<div class="card"><p style="margin:0">Pick a calendar above.</p></div>'; return; }
  const o = CALOPT.options || {};
  const asg = o.assignment || { mode: 'round_robin' };
  const rec = o.recurring || {};
  const seats = o.seats || {};
  const terr = o.territory || {};
  const freqs = rec.frequencies || [];
  const linkedIds = CALOPT.staff.map(function (s) { return s.staff.id; });
  const staffOptions = CALOPT.staff.map(function (s) {
    return '<option value="' + coEsc(s.staff.id) + '">' + coEsc(s.staff.name) + '</option>';
  }).join('');
  const unlinked = CALOPT.tenantStaff.filter(function (s) { return linkedIds.indexOf(s.id) === -1; });

  body.innerHTML =
    // ── OPTIONS ──
    '<div class="card" style="margin-bottom:14px"><h3 style="margin:0 0 4px">Who gets the booking</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 10px">With no staff linked, every mode behaves exactly like today\u2019s calendar.</p>' +
    '<div class="form-group"><label>Assignment</label><select id="coOptAssignment" class="form-input">' +
    '<option value="off"' + (asg.mode === 'off' ? ' selected' : '') + '>Off — the calendar behaves as it does today</option>' +
    '<option value="round_robin"' + (asg.mode === 'round_robin' ? ' selected' : '') + '>Round robin — rotate or go to whoever is free</option>' +
    '<option value="collective"' + (asg.mode === 'collective' ? ' selected' : '') + '>Collective — a time only when everyone required is free</option>' +
    '</select></div>' +
    '<div class="form-group"><label>Round-robin order</label><select id="coOptStrategy" class="form-input">' +
    '<option value="rotate"' + (asg.strategy === 'rotate' ? ' selected' : '') + '>Rotate evenly (whoever was assigned longest ago)</option>' +
    '<option value="least_booked"' + (asg.strategy === 'least_booked' ? ' selected' : '') + '>Whoever has the fewest bookings that week</option>' +
    '<option value="priority"' + (asg.strategy === 'priority' ? ' selected' : '') + '>In the order set on the staff list (priority)</option>' +
    '</select></div>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptPickStaff"' + (o.customer_can_pick_staff ? ' checked' : '') + '> Let the customer choose the person from the eligible ones</label>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<h3 style="margin:0 0 8px">Service menu</h3>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptServiceMenu"' + (o.service_menu !== false ? ' checked' : '') + '> Use the service menu below once any service exists</label>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptRequireService"' + (o.require_service_choice !== false ? ' checked' : '') + '> When services exist, a booking must pick one</label>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<h3 style="margin:0 0 8px">Repeating visits</h3>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptRecAllowed"' + (rec.allowed ? ' checked' : '') + '> Customers may book a repeating visit (appointment calendars only)</label>' +
    '<div style="display:flex;gap:14px;flex-wrap:wrap;font-size:13px;margin:4px 0 8px">' +
    '<label><input type="checkbox" id="coFreqWeekly"' + (freqs.indexOf('weekly') !== -1 ? ' checked' : '') + '> Weekly</label>' +
    '<label><input type="checkbox" id="coFreqMonthlyDate"' + (freqs.indexOf('monthly_date') !== -1 ? ' checked' : '') + '> Monthly on a date</label>' +
    '<label><input type="checkbox" id="coFreqMonthlyWeekday"' + (freqs.indexOf('monthly_weekday') !== -1 ? ' checked' : '') + '> Monthly on a weekday (e.g. 2nd Tuesday)</label>' +
    '</div>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:130px"><label>Most visits in one series</label><input id="coOptRecMax" type="number" min="1" max="104" class="form-input" value="' + coEsc(rec.max_occurrences || 12) + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:130px"><label>Largest “every N”</label><input id="coOptRecInterval" type="number" min="1" max="12" class="form-input" value="' + coEsc(rec.max_interval || 4) + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:170px"><label>When a visit is taken</label><select id="coOptRecPolicy" class="form-input">' +
    '<option value="all_or_nothing"' + (rec.policy !== 'skip_conflicts' ? ' selected' : '') + '>Book every visit or none</option>' +
    '<option value="skip_conflicts"' + (rec.policy === 'skip_conflicts' ? ' selected' : '') + '>Book the free visits, list the ones that weren\u2019t</option>' +
    '</select></div></div>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptRecSameStaff"' + (rec.keep_same_staff !== false ? ' checked' : '') + '> Try to give every visit to the same person</label>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<h3 style="margin:0 0 8px">Seats in one booking</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">For calendars with dated slots that hold several people (a class, a tour). One booking can take several seats; the slot can never be oversold.</p>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:120px"><label>Fewest seats</label><input id="coOptSeatsMin" type="number" min="1" max="1000" class="form-input" value="' + coEsc(seats.min_per_booking || 1) + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:120px"><label>Most seats</label><input id="coOptSeatsMax" type="number" min="1" max="1000" class="form-input" value="' + coEsc(seats.max_per_booking || 10) + '"></div></div>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptSeatsNames"' + (seats.collect_attendee_names ? ' checked' : '') + '> Ask for one name per seat</label>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<h3 style="margin:0 0 8px">Service-area routing</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">Once any linked person has a service area, the customer\u2019s address decides who may take the booking.</p>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptRouting"' + (terr.routing !== false ? ' checked' : '') + '> Route by the customer\u2019s address</label>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptFallbackNoCoverage"' + (terr.fallback_no_coverage !== false ? ' checked' : '') + '> Nobody covers the address — keep the request for me (dispatch queue) instead of refusing</label>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptFallbackFull"' + (terr.fallback_when_full ? ' checked' : '') + '> Someone covers it but nobody is free — keep the request for me too</label>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:150px"><label>Minutes between offered times</label><input id="coOptSlotStep" type="number" min="5" max="1440" class="form-input" placeholder="(the service\u2019s own length)" value="' + (o.slot_step_minutes == null ? '' : coEsc(o.slot_step_minutes)) + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:130px"><label>Hold a person for (minutes)</label><input id="coOptHold" type="number" min="1" max="60" class="form-input" value="' + coEsc(o.hold_minutes || 10) + '"></div></div>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coOptRangeInclusive"' + (o.range_end_inclusive !== false ? ' checked' : '') + '> Count the last day of a date range (Jan 1 to Jan 3 = 3 days)</label>' +
    '<button class="btn btn-primary btn-sm" onclick="coSaveOptions()">Save options</button>' +
    '</div>' +

    // ── STAFF ──
    '<div class="card" style="margin-bottom:14px"><h3 style="margin:0 0 4px">Staff and subcontractors</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 10px">Each person has their own hours and the places they cover. A booking goes only to someone whose area matches the customer\u2019s address and whose hours cover the time.</p>' +
    (CALOPT.staff.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>Name</th><th>Hours</th><th>Covers</th><th>Priority</th><th></th></tr></thead><tbody>' +
      CALOPT.staff.map(function (c) {
        const s = c.staff;
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0">' + coEsc(s.name) + (s.active ? '' : ' <em>(inactive)</em>') + (c.link.active ? '' : ' <em>(not taking bookings)</em>') + '<br><span style="font-size:11px;color:var(--text-secondary)">' + coEsc(s.email || '') + ' ' + coEsc(s.tz || '') + '</span></td>' +
          '<td>' + coEsc(coHoursSummary(s.weekly_hours)) + '</td>' +
          '<td>' + coEsc(coAreasSummary(s.service_areas)) + '</td>' +
          '<td>' + coEsc(c.link.priority) + '</td>' +
          '<td style="white-space:nowrap"><button class="btn btn-ghost btn-xs" onclick="coEditStaff(\'' + coEsc(s.id) + '\')">Edit</button> ' +
          '<button class="btn btn-ghost btn-xs" onclick="coUnlinkStaff(\'' + coEsc(s.id) + '\')">Remove from calendar</button></td></tr>';
      }).join('') + '</tbody></table>'
      : '<p style="font-size:13px;color:var(--text-secondary)">Nobody is linked to this calendar yet — it behaves exactly as it does today.</p>') +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<h4 style="margin:0 0 8px">Add a person</h4>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:160px"><label>Name</label><input id="coStaffName" class="form-input" placeholder="Ana — Miami"></div>' +
    '<div class="form-group" style="flex:1;min-width:160px"><label>Email</label><input id="coStaffEmail" class="form-input" placeholder="ana@yourbusiness.com"></div>' +
    '<div class="form-group" style="flex:1;min-width:130px"><label>Phone</label><input id="coStaffPhone" class="form-input"></div>' +
    '<div class="form-group" style="flex:1;min-width:150px"><label>Time zone</label><input id="coStaffTz" class="form-input" placeholder="America/New_York"></div></div>' +
    '<div class="form-group"><label>Days they work</label><div style="display:flex;gap:10px;flex-wrap:wrap;font-size:13px">' +
    CALOPT_DAYS.map(function (d, i) { return '<label><input type="checkbox" id="coHr' + d[0] + '"' + (i < 5 ? ' checked' : '') + '> ' + d[1] + '</label>'; }).join('') + '</div></div>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:120px"><label>From</label><input id="coHrFrom" class="form-input" value="09:00"></div>' +
    '<div class="form-group" style="flex:1;min-width:120px"><label>To</label><input id="coHrTo" class="form-input" value="17:00"></div></div>' +
    '<div class="form-group"><label>The places they cover (one per line)</label><textarea id="coStaffAreas" class="form-input" rows="3" placeholder="331*\nFL\nnationwide"></textarea>' +
    '<span class="form-hint">A ZIP code (33101) or ZIP prefix (331*), a two-letter state (FL), <code>county:FL:Miami-Dade</code>, <code>radius:25.76,-80.19,15</code> (miles from a point), or <code>nationwide</code>. Leave empty for anywhere.</span></div>' +
    (unlinked.length ? '<div class="form-group"><label>Or link someone already on your staff list</label><select id="coLinkExisting" class="form-input"><option value="">— choose —</option>' +
      unlinked.map(function (s) { return '<option value="' + coEsc(s.id) + '">' + coEsc(s.name) + '</option>'; }).join('') + '</select></div>' : '') +
    '<button class="btn btn-primary btn-sm" onclick="coAddStaff()">Add to this calendar</button>' +
    '</div>' +

    // ── SERVICE MENU ──
    '<div class="card" style="margin-bottom:14px"><h3 style="margin:0 0 4px">Service menu</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 10px">Several services on this one calendar, each with its own length, price and buffers. Leave it empty and the calendar books its own default length and price as today.</p>' +
    (CALOPT.services.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>Service</th><th>Length</th><th>Price</th><th>Buffers</th><th></th></tr></thead><tbody>' +
      CALOPT.services.map(function (s) {
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0">' + coEsc(s.name) + (s.active === false ? ' <em>(off)</em>' : '') + (s.description ? '<br><span style="font-size:11px;color:var(--text-secondary)">' + coEsc(s.description) + '</span>' : '') + '</td>' +
          '<td>' + coEsc(s.duration_minutes == null ? 'calendar default' : s.duration_minutes + ' min') + '</td>' +
          '<td>' + coEsc(s.price_cents == null ? 'calendar default' : coMoney(s.price_cents)) + '</td>' +
          '<td>' + coEsc((s.buffer_before_minutes || 0) + ' before / ' + (s.buffer_after_minutes || 0) + ' after') + '</td>' +
          '<td><button class="btn btn-ghost btn-xs" onclick="coDeleteService(\'' + coEsc(s.id) + '\')">Remove</button></td></tr>';
      }).join('') + '</tbody></table>'
      : '<p style="font-size:13px;color:var(--text-secondary)">No services yet.</p>') +
    '<hr style="border:0;border-top:1px solid var(--border);margin:12px 0">' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:2;min-width:170px"><label>Service name</label><input id="coSvcName" class="form-input" placeholder="Deep clean"></div>' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>Minutes</label><input id="coSvcMinutes" type="number" min="5" max="1440" class="form-input" placeholder="60"></div>' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>Price ($)</label><input id="coSvcPrice" type="number" min="0" step="0.01" class="form-input" placeholder="0"></div>' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>Buffer before (min)</label><input id="coSvcBufBefore" type="number" min="0" max="480" class="form-input" value="0"></div>' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>Buffer after (min)</label><input id="coSvcBufAfter" type="number" min="0" max="480" class="form-input" value="0"></div></div>' +
    '<button class="btn btn-primary btn-sm" onclick="coAddService()">Add service</button>' +
    '</div>' +

    // ── DISPATCH QUEUE ──
    '<div class="card" style="margin-bottom:14px"><h3 style="margin:0 0 4px">Dispatch queue</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 10px">Requests nobody covered, or nobody was free for. Assign one to a person and it becomes a real booking; close it when you have handled it another way.</p>' +
    (CALOPT.dispatch.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>When</th><th>Customer</th><th>Where</th><th>Why it waited</th><th>Status</th><th></th></tr></thead><tbody>' +
      CALOPT.dispatch.map(function (r) {
        const why = r.reason === 'no_coverage' ? 'Nobody covers this address' : 'Everyone who covers it was busy';
        const when = r.starts_at ? coWhen(r.starts_at) : (r.start_date ? coDate(r.start_date) + (r.end_date ? ' → ' + coDate(r.end_date) : '') : '—');
        const open = r.status === 'open';
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0">' + coEsc(when) + '<br><span style="font-size:11px;color:var(--text-secondary)">asked ' + coEsc(coWhen(r.created_at)) + '</span></td>' +
          '<td>' + coEsc((r.customer && (r.customer.name || r.customer.email || r.customer.phone)) || '—') + '</td>' +
          '<td>' + coEsc((r.location && (r.location.address || r.location.zip)) || '—') + '</td>' +
          '<td>' + coEsc(why) + '</td>' +
          '<td>' + coEsc(r.status === 'open' ? 'waiting' : r.status) + '</td>' +
          '<td style="white-space:nowrap">' + (open ?
            '<select id="coDispStaff_' + coEsc(r.id) + '" class="form-input" style="display:inline-block;width:auto">' + (staffOptions || '<option value="">no staff linked</option>') + '</select> ' +
            '<button class="btn btn-primary btn-xs" onclick="coAssignDispatch(\'' + coEsc(r.id) + '\')">Assign</button> ' +
            '<button class="btn btn-ghost btn-xs" onclick="coCloseDispatch(\'' + coEsc(r.id) + '\')">Close</button>'
            : (r.booking_id ? '<span style="font-size:12px">Booked</span>' : '')) + '</td></tr>';
      }).join('') + '</tbody></table>'
      : '<p style="font-size:13px;color:var(--text-secondary)">Nothing waiting — every request was covered.</p>') +
    '</div>' +

    // ── CONNECT YOUR OWN APP ──
    '<div class="card" style="margin-bottom:14px"><h3 style="margin:0 0 4px">Connect your own app</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 10px">Let your website or another system read your calendars, check times and book, using an account key. Keys are shown once, stored scrambled, and can be revoked at any time. Your app calls <code>/api/v1/calendars</code> and <code>/api/v1/bookings</code> with <code>Authorization: Bearer cswk_…</code>.</p>' +
    (CALOPT.newKey ? '<div class="alert alert-success" style="margin-bottom:10px"><strong>New key — copy it now, it will not be shown again:</strong><br><code style="word-break:break-all">' + coEsc(CALOPT.newKey) + '</code></div>' : '') +
    (CALOPT.keys.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>Name</th><th>Key</th><th>Can</th><th>Last used</th><th></th></tr></thead><tbody>' +
      CALOPT.keys.map(function (k) {
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0">' + coEsc(k.name) + '</td><td><code>' + coEsc(k.prefix) + '…</code></td>' +
          '<td>' + coEsc((k.scopes || []).join(', ')) + '</td><td>' + coEsc(coWhen(k.last_used_at)) + '</td>' +
          '<td>' + (k.revoked_at ? '<em>revoked</em>' : '<button class="btn btn-ghost btn-xs" onclick="coRevokeKey(\'' + coEsc(k.id) + '\')">Revoke</button>') + '</td></tr>';
      }).join('') + '</tbody></table>' : '<p style="font-size:13px;color:var(--text-secondary)">No keys yet.</p>') +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;margin-top:8px">' +
    '<div class="form-group" style="flex:1;min-width:180px"><label>Key name</label><input id="coKeyName" class="form-input" placeholder="My booking website"></div>' +
    '<div class="form-group" style="flex:1;min-width:220px"><label>What it may do</label><div style="display:flex;gap:12px;font-size:13px;padding-top:6px">' +
    '<label><input type="checkbox" id="coKeyRead" checked> Read calendars and times</label>' +
    '<label><input type="checkbox" id="coKeyBook" checked> Create and change bookings</label></div></div></div>' +
    '<button class="btn btn-primary btn-sm" onclick="coCreateKey()">Create key</button>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:14px 0">' +
    '<h4 style="margin:0 0 6px">Webhooks</h4>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">We call your URL when something happens (a booking is made, moved or cancelled; a dispatch request is kept). Every call is signed with the secret you get once, <code>CoreSwift-Signature: t=…,v1=…</code>, and retried if your server is down. A test sends one ping now.</p>' +
    (CALOPT.newSecret ? '<div class="alert alert-success" style="margin-bottom:10px"><strong>New signing secret — copy it now:</strong><br><code style="word-break:break-all">' + coEsc(CALOPT.newSecret) + '</code></div>' : '') +
    (CALOPT.hooks.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>URL</th><th>Events</th><th></th></tr></thead><tbody>' +
      CALOPT.hooks.map(function (h) {
        const dels = CALOPT.hookDeliveries[h.id] || null;
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0;word-break:break-all">' + coEsc(h.url) + (h.active ? '' : ' <em>(paused)</em>') + '</td>' +
          '<td>' + coEsc((h.events || []).join(', ')) + '</td>' +
          '<td style="white-space:nowrap"><button class="btn btn-ghost btn-xs" onclick="coTestHook(\'' + coEsc(h.id) + '\')">Test</button> ' +
          '<button class="btn btn-ghost btn-xs" onclick="coHookDeliveries(\'' + coEsc(h.id) + '\')">Deliveries</button> ' +
          '<button class="btn btn-ghost btn-xs" onclick="coDeleteHook(\'' + coEsc(h.id) + '\')">Delete</button></td></tr>' +
          (dels ? '<tr><td colspan="3" style="padding:6px 0 10px"><table style="width:100%;font-size:12px;border-collapse:collapse">' +
            (dels.length ? dels.map(function (d) {
              return '<tr style="border-top:1px solid var(--border)"><td>' + coEsc(d.event_type) + '</td><td>' + coEsc(d.status) + '</td><td>tries: ' + coEsc(d.attempts) + '</td><td>' + coEsc(d.last_status == null ? '' : 'HTTP ' + d.last_status) + '</td><td>' + coEsc(d.last_error || '') + '</td><td>' + coEsc(coWhen(d.created_at)) + '</td>' +
                (d.status !== 'delivered' ? '<td><button class="btn btn-ghost btn-xs" onclick="coRetryDelivery(\'' + coEsc(d.id) + '\',\'' + coEsc(h.id) + '\')">Retry</button></td>' : '<td></td>') + '</tr>';
            }).join('') : '<tr><td>Nothing delivered yet.</td></tr>') + '</table></td></tr>' : '');
      }).join('') + '</tbody></table>' : '<p style="font-size:13px;color:var(--text-secondary)">No webhook URLs yet.</p>') +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;margin-top:8px">' +
    '<div class="form-group" style="flex:2;min-width:220px"><label>Your URL (https)</label><input id="coHookUrl" class="form-input" placeholder="https://myapp.example.com/hooks/coreswift"></div>' +
    '<div class="form-group" style="flex:2;min-width:260px"><label>Events</label><div style="display:flex;gap:12px;flex-wrap:wrap;font-size:13px;padding-top:6px">' +
    '<label><input type="checkbox" data-cohookev="booking.created" checked> Booking made</label>' +
    '<label><input type="checkbox" data-cohookev="booking.rescheduled" checked> Booking moved</label>' +
    '<label><input type="checkbox" data-cohookev="booking.cancelled" checked> Booking cancelled</label>' +
    '<label><input type="checkbox" data-cohookev="dispatch.request_created" checked> Dispatch request</label></div></div></div>' +
    '<button class="btn btn-primary btn-sm" onclick="coCreateHook()">Add webhook</button>' +
    '<hr style="border:0;border-top:1px solid var(--border);margin:14px 0">' +
    '<h4 style="margin:0 0 6px">Calendar feed (iCal)</h4>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">A private link you paste into Google or Apple Calendar to see this calendar\u2019s bookings. Anyone with the link can see them, so revoke it if it leaks.</p>' +
    (CALOPT.newFeedPath ? '<div class="alert alert-success" style="margin-bottom:10px"><strong>New feed link — copy it now:</strong><br><code style="word-break:break-all">' + coEsc((typeof location !== 'undefined' ? location.origin : '') + CALOPT.newFeedPath) + '</code></div>' : '') +
    (CALOPT.feeds.length ? '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left;color:var(--text-secondary)"><th>For</th><th>Created</th><th></th></tr></thead><tbody>' +
      CALOPT.feeds.map(function (f) {
        const tgt = f.target && f.target.type === 'staff' ? 'One person\u2019s bookings' : 'One calendar\u2019s bookings';
        return '<tr style="border-top:1px solid var(--border)"><td style="padding:6px 0">' + coEsc(tgt) + '</td><td>' + coEsc(coWhen(f.created_at)) + '</td>' +
          '<td>' + (f.revoked_at ? '<em>revoked</em>' : '<button class="btn btn-ghost btn-xs" onclick="coRevokeFeed(\'' + coEsc(f.id) + '\')">Revoke</button>') + '</td></tr>';
      }).join('') + '</tbody></table>' : '<p style="font-size:13px;color:var(--text-secondary)">No feed links yet.</p>') +
    '<div style="display:flex;gap:10px;align-items:flex-end;flex-wrap:wrap;margin-top:8px">' +
    '<div class="form-group" style="flex:1;min-width:200px;margin:0"><label>Feed for</label><select id="coFeedTarget" class="form-input">' +
    '<option value="calendar">This calendar</option>' +
    CALOPT.staff.map(function (c) { return '<option value="staff:' + coEsc(c.staff.id) + '">' + coEsc(c.staff.name) + '\u2019s bookings</option>'; }).join('') +
    '</select></div>' +
    '<button class="btn btn-primary btn-sm" onclick="coCreateFeed()">Create feed link</button></div>' +
    '</div>' +

    // ── WHERE TO GO NEXT ──
    '<div class="card"><h3 style="margin:0 0 6px">Where this shows up</h3>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:0 0 8px">The public booking page uses these options as soon as a calendar has a service menu or linked staff. The booking page is <code>/book.html</code> (and your calendar address). Your own app and AI agents use the same account keys: <code>/api/v1/calendars</code>, <code>/api/v1/bookings</code>, and the MCP server at <code>/api/calendar-options/mcp</code> (tools: list_calendars, get_calendar, get_availability, create_booking, get_booking, list_bookings, reschedule_booking, cancel_booking). The iCal feed is <code>/api/ical/&lt;your feed token&gt;.ics</code>.</p></div>';
}

// ── actions ─────────────────────────────────────────────────────────────────────────────────
function coFlash(msg) { CALOPT.msg = msg || ''; CALOPT.err = ''; }
function coFail(e) { CALOPT.err = (e && e.message) ? e.message : String(e); CALOPT.msg = ''; }

function coOptsPayloadFromForm() {
  const o = Object.assign({}, CALOPT.options || {});
  const mode = (document.getElementById('coOptAssignment') || {}).value || 'off';
  const strat = (document.getElementById('coOptStrategy') || {}).value || 'rotate';
  let required = [];
  if (CALOPT.options && CALOPT.options.assignment && CALOPT.options.assignment.mode === 'collective') {
    required = CALOPT.options.assignment.required_staff_ids || [];
  }
  o.assignment = mode === 'collective' ? { mode: 'collective', required_staff_ids: required }
    : mode === 'off' ? { mode: 'off' }
      : { mode: 'round_robin', strategy: strat };
  o.customer_can_pick_staff = !!(document.getElementById('coOptPickStaff') || {}).checked;
  o.service_menu = !!(document.getElementById('coOptServiceMenu') || {}).checked;
  o.require_service_choice = !!(document.getElementById('coOptRequireService') || {}).checked;
  o.recurring = {
    allowed: !!(document.getElementById('coOptRecAllowed') || {}).checked,
    frequencies: []
      .concat((document.getElementById('coFreqWeekly') || {}).checked ? ['weekly'] : [])
      .concat((document.getElementById('coFreqMonthlyDate') || {}).checked ? ['monthly_date'] : [])
      .concat((document.getElementById('coFreqMonthlyWeekday') || {}).checked ? ['monthly_weekday'] : []),
    max_occurrences: parseInt((document.getElementById('coOptRecMax') || {}).value || '12', 10),
    max_interval: parseInt((document.getElementById('coOptRecInterval') || {}).value || '4', 10),
    policy: (document.getElementById('coOptRecPolicy') || {}).value || 'all_or_nothing',
    keep_same_staff: !!(document.getElementById('coOptRecSameStaff') || {}).checked,
    auto_extend: false,
  };
  if (!o.recurring.allowed && !o.recurring.frequencies.length) o.recurring.frequencies = ['weekly'];
  o.seats = {
    min_per_booking: parseInt((document.getElementById('coOptSeatsMin') || {}).value || '1', 10),
    max_per_booking: parseInt((document.getElementById('coOptSeatsMax') || {}).value || '10', 10),
    collect_attendee_names: !!(document.getElementById('coOptSeatsNames') || {}).checked,
  };
  o.territory = {
    routing: !!(document.getElementById('coOptRouting') || {}).checked,
    fallback_no_coverage: !!(document.getElementById('coOptFallbackNoCoverage') || {}).checked,
    fallback_when_full: !!(document.getElementById('coOptFallbackFull') || {}).checked,
  };
  const step = (document.getElementById('coOptSlotStep') || {}).value;
  o.slot_step_minutes = step ? parseInt(step, 10) : null;
  o.hold_minutes = parseInt((document.getElementById('coOptHold') || {}).value || '10', 10);
  o.range_end_inclusive = !!(document.getElementById('coOptRangeInclusive') || {}).checked;
  return o;
}

window.coSaveOptions = async function () {
  try {
    CALOPT.options = await API.put('/calendar-options/calendars/' + CALOPT.cal + '/options', coOptsPayloadFromForm());
    coFlash('Options saved.');
  } catch (e) { coFail(e); }
  coRender();
};

window.coAddStaff = async function () {
  const existing = (document.getElementById('coLinkExisting') || {}).value;
  try {
    let body;
    if (existing) {
      body = { id: existing };
    } else {
      const name = ((document.getElementById('coStaffName') || {}).value || '').trim();
      if (!name) { coFail(new Error('Give the person a name.')); coRender(); return; }
      body = {
        name: name,
        email: ((document.getElementById('coStaffEmail') || {}).value || '').trim() || null,
        phone: ((document.getElementById('coStaffPhone') || {}).value || '').trim() || null,
        tz: ((document.getElementById('coStaffTz') || {}).value || '').trim() || null,
        weekly_hours: coHoursFromForm(),
        service_areas: coParseAreas((document.getElementById('coStaffAreas') || {}).value || ''),
      };
    }
    await API.post('/calendar-options/calendars/' + CALOPT.cal + '/staff', body);
    coFlash(existing ? 'Person linked to this calendar.' : 'Person added to this calendar.');
    await coPickCalendar(CALOPT.cal);
    return;
  } catch (e) { coFail(e); }
  coRender();
};

window.coEditStaff = function (sid) {
  const item = CALOPT.staff.find(function (c) { return c.staff.id === sid; });
  if (!item) return;
  const s = item.staff;
  const days = coDaysOf(s.weekly_hours);
  const first = (s.weekly_hours && CALOPT_DAYS.map(function (d) { return (s.weekly_hours[d[0]] || [])[0]; }).find(Boolean)) || null;
  showModal('Edit ' + s.name,
    '<div class="form-group"><label>Name</label><input id="coEditName" class="form-input" value="' + coEsc(s.name) + '"></div>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:140px"><label>Email</label><input id="coEditEmail" class="form-input" value="' + coEsc(s.email || '') + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:140px"><label>Phone</label><input id="coEditPhone" class="form-input" value="' + coEsc(s.phone || '') + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:150px"><label>Time zone</label><input id="coEditTz" class="form-input" value="' + coEsc(s.tz || '') + '" placeholder="America/New_York"></div></div>' +
    '<div class="form-group"><label>Days they work</label><div style="display:flex;gap:10px;flex-wrap:wrap;font-size:13px">' +
    CALOPT_DAYS.map(function (d) { return '<label><input type="checkbox" id="coEHr' + d[0] + '"' + (days[d[0]] ? ' checked' : '') + '> ' + d[1] + '</label>'; }).join('') + '</div></div>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>From</label><input id="coEHrFrom" class="form-input" value="' + coEsc(first ? first.start : '09:00') + '"></div>' +
    '<div class="form-group" style="flex:1;min-width:110px"><label>To</label><input id="coEHrTo" class="form-input" value="' + coEsc(first ? first.end : '17:00') + '"></div></div>' +
    '<div class="form-group"><label>Places covered (one per line)</label><textarea id="coEditAreas" class="form-input" rows="3">' + coEsc(coAreasInputText(s.service_areas)) + '</textarea>' +
    '<span class="form-hint">ZIP code or prefix (331*, 33101), state (FL), county:FL:Miami-Dade, radius:lat,lon,miles, or nationwide.</span></div>' +
    '<label style="display:block;font-size:13px;margin:6px 0"><input type="checkbox" id="coEditActive"' + (s.active ? ' checked' : '') + '> Taking bookings</label>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="coEditSave">Save</button>');
  const b = document.getElementById('coEditSave');
  if (b) b.addEventListener('click', async function () {
    const h = {};
    const picked = [];
    CALOPT_DAYS.forEach(function (d) {
      const box = document.getElementById('coEHr' + d[0]);
      if (box && box.checked) picked.push(d[0]);
    });
    const from = (document.getElementById('coEHrFrom') || {}).value || '09:00';
    const to = (document.getElementById('coEHrTo') || {}).value || '17:00';
    CALOPT_DAYS.forEach(function (d) { h[d[0]] = picked.indexOf(d[0]) !== -1 ? [{ start: from, end: to }] : []; });
    b.disabled = true;
    try {
      await API.put('/calendar-options/staff/' + sid, {
        name: ((document.getElementById('coEditName') || {}).value || '').trim(),
        email: ((document.getElementById('coEditEmail') || {}).value || '').trim(),
        phone: ((document.getElementById('coEditPhone') || {}).value || '').trim(),
        tz: ((document.getElementById('coEditTz') || {}).value || '').trim(),
        weekly_hours: h,
        service_areas: coParseAreas((document.getElementById('coEditAreas') || {}).value || ''),
        active: !!(document.getElementById('coEditActive') || {}).checked,
      });
      closeModal();
      CALOPT.msg = 'Person updated.';
      await coPickCalendar(CALOPT.cal);
    } catch (e) { b.disabled = false; toast(e.message, 'error'); }
  });
};

window.coUnlinkStaff = async function (sid) {
  if (!confirm('Remove this person from this calendar? Their existing bookings stay as they are.')) return;
  try {
    await API.del('/calendar-options/calendars/' + CALOPT.cal + '/staff/' + sid);
    CALOPT.msg = 'Removed from this calendar. Their existing bookings stay.';
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coAddService = async function () {
  const name = ((document.getElementById('coSvcName') || {}).value || '').trim();
  if (!name) { coFail(new Error('Give the service a name.')); coRender(); return; }
  const mins = (document.getElementById('coSvcMinutes') || {}).value;
  const price = (document.getElementById('coSvcPrice') || {}).value;
  try {
    await API.post('/calendar-options/calendars/' + CALOPT.cal + '/services', {
      name: name,
      duration_minutes: mins ? parseInt(mins, 10) : null,
      price_cents: price ? Math.round(parseFloat(price) * 100) : null,
      buffer_before_minutes: parseInt((document.getElementById('coSvcBufBefore') || {}).value || '0', 10),
      buffer_after_minutes: parseInt((document.getElementById('coSvcBufAfter') || {}).value || '0', 10),
      active: true,
    });
    coFlash('Service added.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coDeleteService = async function (sid) {
  if (!confirm('Remove this service?')) return;
  try {
    await API.del('/calendar-options/calendars/' + CALOPT.cal + '/services/' + sid);
    CALOPT.msg = 'Service removed.';
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coAssignDispatch = async function (rid) {
  const sel = document.getElementById('coDispStaff_' + rid);
  const sid = sel ? sel.value : '';
  if (!sid) { CALOPT.err = 'Link a staff member to this calendar first.'; coRender(); return; }
  try {
    await API.post('/calendar-options/dispatch/' + rid + '/assign', { staff_id: sid });
    coFlash('Assigned — it is a real booking now.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coCloseDispatch = async function (rid) {
  if (!confirm('Close this request without booking it?')) return;
  try {
    await API.post('/calendar-options/dispatch/' + rid + '/close', {});
    coFlash('Request closed.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coCreateKey = async function () {
  const name = ((document.getElementById('coKeyName') || {}).value || '').trim();
  if (!name) { CALOPT.err = 'Give the key a name, like the app it is for.'; coRender(); return; }
  const scopes = [];
  if ((document.getElementById('coKeyRead') || {}).checked) scopes.push('read');
  if ((document.getElementById('coKeyBook') || {}).checked) scopes.push('book');
  if (!scopes.length) { CALOPT.err = 'Pick at least one scope: read or book.'; coRender(); return; }
  try {
    const r = await API.post('/calendar-options/api-keys', { name: name, scopes: scopes });
    CALOPT.newKey = r.key;
    coFlash('Key created. Copy it now — it will not be shown again.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coRevokeKey = async function (id) {
  if (!confirm('Revoke this key? Any app using it stops working immediately.')) return;
  try {
    await API.post('/calendar-options/api-keys/' + id + '/revoke', {});
    coFlash('Key revoked.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coCreateHook = async function () {
  const url = ((document.getElementById('coHookUrl') || {}).value || '').trim();
  if (!url) { CALOPT.err = 'Enter your webhook URL first.'; coRender(); return; }
  const events = [];
  document.querySelectorAll('[data-cohookev]').forEach(function (el) {
    if (el.checked) events.push(el.getAttribute('data-cohookev'));
  });
  if (!events.length) { CALOPT.err = 'Tick at least one event.'; coRender(); return; }
  try {
    const r = await API.post('/calendar-options/webhooks', { url: url, events: events });
    CALOPT.newSecret = r.signing_secret;
    coFlash('Webhook added. Copy the signing secret now — it will not be shown again.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coTestHook = async function (id) {
  try {
    const d = await API.post('/calendar-options/webhooks/' + id + '/test', {});
    coFlash(d.status === 'delivered' ? 'Test delivered (HTTP ' + (d.last_status || 200) + ').' : 'Test sent — your server answered: ' + (d.last_error || d.status));
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coHookDeliveries = async function (id) {
  try {
    CALOPT.hookDeliveries[id] = await API.get('/calendar-options/webhooks/' + id + '/deliveries');
  } catch (e) { coFail(e); }
  coRender();
};

window.coRetryDelivery = async function (id, hookId) {
  try {
    await API.post('/calendar-options/webhook-deliveries/' + id + '/retry', {});
    CALOPT.hookDeliveries[hookId] = await API.get('/calendar-options/webhooks/' + hookId + '/deliveries');
    coFlash('Retried.');
  } catch (e) { coFail(e); }
  coRender();
};

window.coDeleteHook = async function (id) {
  if (!confirm('Delete this webhook? Its delivery history stays for your records.')) return;
  try {
    await API.del('/calendar-options/webhooks/' + id);
    coFlash('Webhook deleted.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coCreateFeed = async function () {
  const v = (document.getElementById('coFeedTarget') || {}).value || 'calendar';
  const target = v.indexOf('staff:') === 0 ? { type: 'staff', staff_id: v.slice(6) } : { type: 'calendar', calendar_id: CALOPT.cal };
  try {
    const r = await API.post('/calendar-options/feeds', target);
    CALOPT.newFeedPath = r.path;
    coFlash('Feed link created. Copy it now.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};

window.coRevokeFeed = async function (id) {
  if (!confirm('Revoke this feed link? Anyone using it stops seeing your bookings.')) return;
  try {
    await API.post('/calendar-options/feeds/' + id + '/revoke', {});
    coFlash('Feed link revoked.');
    await coPickCalendar(CALOPT.cal);
  } catch (e) { coFail(e); coRender(); }
};
