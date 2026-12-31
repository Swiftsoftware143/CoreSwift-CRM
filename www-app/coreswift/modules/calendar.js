/* CoreSwift console module: calendar
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ── BYOK / OAuth-gated blocks (t_cb0ddb83) ─────────────────────────────────────
// ═══════════════════════════════════════════════════════════════════════════════
// BYOK / OAuth-gated blocks — google-calendar, telnyx, private-email, native sync
//
// Every route in these four blocks was registered on the backend with no shipped
// caller. This is the caller. Ground rules that shaped it:
//  * a PER-TENANT credential (provider_keys, via the Integration Center) is the only
//    way in. With no key there is no fake success: each surface renders the exact
//    sentence the API answered, plus where to fix it;
//  * a machine surface (Google's OAuth redirect, provider webhooks) is never driven
//    from here — Google calls it, this only STARTS the flow;
//  * every request body is what the Rust struct actually requires, probed live first
//    (send-sms wants from/to/body; numbers wants `number`; sync/pull wants
//    entity_type; auto-replies wants domain_id; send wants from_address).
// ═══════════════════════════════════════════════════════════════════════════════

// ── Google Calendar mirroring: rendered inside the Booking screen ─────────────
const GC = { configured: false, items: [], loaded: false };

// ── The hosted calendar address ────────────────────────────────────────────────────────────────
// GET /api/calendar-host returns the address and its custom-domain state. Nothing here is invented:
// every sentence reads a field the server sent, so "verified" on screen means a request to that
// domain really reached this account.
let CALHOST = null;
// The powered-by badge's server-side state (ARCHITECTURE 4.18): GET /api/calendar-host/badge.
let BADGE = null;

async function loadCalendarHost() {
  const el = document.getElementById('calHost');
  if (!el) return;
  try {
    CALHOST = await API.get('/calendar-host');
    try { BADGE = await API.get('/calendar-host/badge'); } catch (_) { BADGE = null; }
    calHostRender();
    // The booking panel's create button is gated on `confirmed`; repaint it with the answer.
    if (document.getElementById('bkWrap') && typeof bkRender === 'function' && typeof BK !== 'undefined') bkRender();
  } catch (e) {
    el.innerHTML = icErr('Could not read your calendar address', e.message);
  }
}

function calHostBadge(status) {
  // (unchanged for the custom-domain state; the address-chosen state is a separate badge below)
  if (status === 'verified') return '<span class="badge badge-success">domain verified</span>';
  if (status === 'pending') return '<span class="badge badge-warning">waiting for DNS</span>';
  return '<span class="badge badge-muted">system address only</span>';
}

/// The address that WORKS RIGHT NOW. A custom domain is only the customer's address once a request
/// to it has really reached this account ('verified'); until then the system address is the live
/// one and the custom domain is a target they are still pointing DNS at. Showing an unpointed domain
/// as "your calendar address … works right away" would hand the customer a broken address to print.
function calHostShownUrl() {
  if (!CALHOST) return '';
  if (CALHOST.custom_domain && CALHOST.custom_domain_status === 'verified') {
    return CALHOST.public_url || CALHOST.calendar_url;
  }
  return CALHOST.calendar_url;
}

function calHostRender() {
  const el = document.getElementById('calHost');
  if (!el || !CALHOST) return;
  const h = CALHOST;
  const url = calHostShownUrl();
  const verified = h.custom_domain && h.custom_domain_status === 'verified';
  const rows =
    '<div class="form-group"><label>' + (verified ? 'Your calendar address' : 'Your calendar address (live now)') + '</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<code id="calHostUrl" style="padding:8px 10px;border-radius:8px;background:rgba(127,127,127,.12)">' + escapeHtml(url) + '</code>' +
        '<button class="btn btn-secondary btn-sm" onclick="calHostCopy()">Copy</button>' +
        '<a class="btn btn-secondary btn-sm" href="' + escapeHtmlAttr(url) + '" target="_blank" rel="noopener">Open</a>' +
      '</div>' +
      '<span class="form-hint">' + (verified
        ? 'Anyone with this address sees your open booking calendars and can reserve a place.'
        : (h.custom_domain && h.custom_domain_status === 'pending'
            ? 'This is the address that works today. Your own domain becomes your calendar address once it is verified below.'
            : (h.confirmed === false
                ? 'This is a placeholder name nobody chose. Pick your address below — calendars and campaigns cannot be created until you do.'
                : 'Anyone with this address sees your open booking calendars and can reserve a place. It works right away — no setup.'))) +
      '</span></div>' +
    '<div class="form-group"><label for="calHostSub">Calendar address name</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input type="text" id="calHostSub" value="' + escapeHtmlAttr(h.subdomain) + '" style="max-width:280px" ' +
          'placeholder="your-business"> ' +
        '<span style="color:var(--text-muted)">.' + escapeHtml(h.system_domain || '') + '</span>' +
        // Clearly the ACCOUNT's address, not a calendar's: these two were confused once already.
        '<button class="btn btn-primary btn-sm" onclick="calHostSaveSub()">Save account address</button>' +
      '</div>' +
      '<span class="form-hint">Letters, numbers and hyphens. This is the address your clients keep, so pick the name you want them to remember.</span></div>' +
    '<div class="form-group"><label for="calHostDomain">Use your own domain (optional)</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input type="text" id="calHostDomain" value="' + escapeHtmlAttr(h.custom_domain || '') + '" style="max-width:320px" ' +
          'placeholder="calendar.yourbusiness.com"> ' +
        '<button class="btn btn-primary btn-sm" onclick="calHostSaveDomain()">Save domain</button>' +
        (h.custom_domain ? '<button class="btn btn-secondary btn-sm" onclick="calHostCheckDomain()">Check now</button>' +
          ' <button class="btn btn-ghost btn-sm" onclick="calHostRemoveDomain()">Remove</button>' : '') +
      '</div>' +
      '<span class="form-hint">Point a CNAME record for your domain at <code>' + escapeHtml(h.custom_domain_target || '') + '</code>, then press Check now. Your address above keeps working either way.</span></div>' +
    // ARCHITECTURE 4.18 — the powered-by badge. The badge is the ONLY thing CoreSwift puts on a
    // customer's public page (no header logo, no splash), and whether it can be removed is a PLAN
    // entitlement the server decides. This control only asks; a plan without the entitlement is
    // answered with a sentence naming the plan that includes it.
    '<div class="form-group"><label>Powered-by badge</label>' +
      (BADGE
        ? '<label style="display:flex;gap:8px;align-items:center;margin:0;cursor:pointer">' +
            '<input type="checkbox" id="calBadgeRemove" ' + (BADGE.shown ? '' : 'checked') +
              ' onchange="calHostBadgeToggle(this.checked)">' +
            '<span>Remove the &ldquo;Powered by CoreSwift&rdquo; badge from my public pages</span>' +
          '</label>' +
          '<span class="form-hint">' + (BADGE.entitled
            ? 'Included on your plan. The badge is the only thing we put on your page.'
            : 'Included on higher plans. Your public page keeps the badge until then.') + '</span>'
        : '<span class="form-hint">Could not read the badge setting just now. Reload the page to try again.</span>') +
      '<div id="calBadgeStatus" style="margin-top:6px;color:var(--text-muted)"></div></div>' +
    '<div style="margin-top:4px">' +
      (h.confirmed ? '<span class="badge badge-success">address chosen</span> '
                   : '<span class="badge badge-warning">address not chosen yet</span> ') +
      calHostBadge(h.custom_domain_status) +
      (h.custom_domain && h.custom_domain_status === 'verified'
        ? ' <span style="color:var(--text-muted);font-size:.85rem">Your clients reach this calendar at <strong>' + escapeHtml(h.custom_domain) + '</strong>.</span>'
        : '') +
      (h.custom_domain_last_error
        ? '<div class="form-hint" style="color:#b42318;margin-top:6px">' + escapeHtml(h.custom_domain_last_error) + '</div>'
        : '') +
    '</div>' +
    '<div id="calHostStatus" style="margin-top:10px;color:var(--text-muted)"></div>';

  el.innerHTML = card('🔗 Your public calendar address', rows) +
    '<div style="height:14px"></div>';
}

/// Ask the SERVER to switch the badge off (or back on). The answer is the server's: a plan that
/// does not include removal comes back with the sentence naming the plan that does, and the
/// checkbox is repainted from the server state rather than from what was clicked.
async function calHostBadgeToggle(remove) {
  let msg = '';
  try {
    BADGE = await API.put('/calendar-host/badge', { remove: !!remove });
    msg = BADGE.shown
      ? 'The badge is shown on your public pages.'
      : 'The badge is removed from your public pages.';
  } catch (e) {
    msg = e && e.message ? e.message : 'Could not change the badge setting.';
    try { BADGE = await API.get('/calendar-host/badge'); } catch (_) { /* keep the last known state */ }
  }
  calHostRender();
  const note = document.getElementById('calBadgeStatus');
  if (note) note.textContent = msg;
}

// ── ONBOARDING STEP 1b: CHOOSE THE ADDRESS (David, 2026-12-09) ────────────────────────────────
// The name is proposed from the business name, editable, checked live while the owner types, and
// REQUIRED: a calendar cannot be created until it is chosen (the server refuses too, with the same
// sentence, so a script that ignores this screen still cannot skip it).
let ADDR = { timer: null, available: null };

function addrCardHtml() {
  if (!CALHOST || CALHOST.confirmed) return '';
  const proposed = CALHOST.proposal || CALHOST.subdomain || '';
  const sys = CALHOST.system_domain || '';
  return '<div class="card" id="addrCard" style="margin-bottom:18px;border:2px solid var(--accent,#2563eb)">' +
    '<h3 style="margin-top:0">1b. Choose your address</h3>' +
    '<p class="muted" style="margin-top:-6px">This is the name your clients will see and remember. ' +
      'Everything you build — calendars, campaigns, pages — hangs off it, so it comes first.</p>' +
    '<label for="addrName">Your address name</label>' +
    '<div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">' +
      '<input id="addrName" value="' + escapeHtmlAttr(proposed) + '" oninput="addrPreview()" ' +
        'style="max-width:260px" autocomplete="off" spellcheck="false">' +
      '<span class="muted">.' + escapeHtml(sys) + '</span>' +
    '</div>' +
    '<div class="muted" id="addrLive" style="margin:8px 0">Your booking link will be ' +
      '<code>https://' + escapeHtml(proposed) + '.' + escapeHtml(sys) + '</code></div>' +
    '<div id="addrVerdict" style="margin:6px 0" class="muted">Checking that name…</div>' +
    '<button class="btn btn-primary" id="addrSave" onclick="addrSave()" disabled>Use this address</button>' +
    '<span class="bk-flash" id="addrFlash"></span>' +
    '<div class="muted" style="margin-top:8px;font-size:.85rem">Letters, numbers and hyphens. ' +
      'System names such as app, www, admin, api, mail, status, booking and docs are kept for the platform.</div>' +
  '</div>';
}

function addrPreview() {
  const inp = document.getElementById('addrName');
  if (!inp || !CALHOST) return;
  const name = (inp.value || '').trim().toLowerCase();
  const sys = CALHOST.system_domain || '';
  const live = document.getElementById('addrLive');
  if (live) live.innerHTML = 'Your booking link will be <code>https://' + escapeHtml(name) + '.' + escapeHtml(sys) + '</code>';
  const verdict = document.getElementById('addrVerdict');
  const save = document.getElementById('addrSave');
  if (save) save.disabled = true;
  ADDR.available = null;
  if (!name) { if (verdict) { verdict.textContent = 'Type the name you want.'; verdict.style.color = ''; } return; }
  if (verdict) { verdict.textContent = 'Checking that name…'; verdict.style.color = ''; }
  clearTimeout(ADDR.timer);
  ADDR.timer = setTimeout(async function () {
    try {
      const r = await API.get('/calendar-host/check?subdomain=' + encodeURIComponent(name));
      // The field may have moved on while the answer was in flight: only apply the answer to the
      // name it was asked about, or a slow reply paints a verdict on a different name.
      const now = (document.getElementById('addrName') || {}).value || '';
      if (now.trim().toLowerCase() !== name) return;
      ADDR.available = !!r.available;
      if (verdict) {
        verdict.textContent = r.available
          ? 'That name is free — your booking link will be ' + r.url
          : (r.reason || 'That name cannot be used. Pick a different one.');
        verdict.style.color = r.available ? '#059669' : '#b42318';
      }
      if (save) save.disabled = !r.available;
    } catch (e) {
      if (verdict) { verdict.textContent = 'Could not check that name: ' + e.message; verdict.style.color = '#b42318'; }
    }
  }, 350);
}

async function addrSave() {
  const inp = document.getElementById('addrName');
  const flash = document.getElementById('addrFlash');
  if (!inp) return;
  const name = (inp.value || '').trim().toLowerCase();
  const btn = document.getElementById('addrSave');
  if (btn) btn.disabled = true;
  try {
    CALHOST = await API.patch('/calendar-host/subdomain', { subdomain: name });
    toast('Your address is saved.', 'success');
    if (document.getElementById('bkWrap')) bkRender(); else calHostRender();
    if (document.getElementById('calHost')) calHostRender();
  } catch (e) {
    if (flash) flash.textContent = e.message;
    if (btn) btn.disabled = false;
  }
}

function calHostSay(text, bad) {
  const st = document.getElementById('calHostStatus');
  if (!st) return;
  st.textContent = text || '';
  st.style.color = bad ? '#b42318' : 'var(--text-muted)';
}

function calHostCopy() {
  const url = calHostShownUrl();
  if (!url) return;
  const done = function () { calHostSay('Address copied.'); };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(url).then(done, function () { calHostSay(url); });
  } else {
    calHostSay(url);
  }
}

async function calHostSaveSub() {
  const inp = document.getElementById('calHostSub');
  if (!inp) return;
  const value = (inp.value || '').trim().toLowerCase();
  if (!value) { calHostSay('Type the name you want, then press Save name.', true); return; }
  try {
    CALHOST = await API.patch('/calendar-host/subdomain', { subdomain: value });
    calHostRender();
    calHostSay('Saved. Your calendar is now at ' + CALHOST.calendar_url + '.');
  } catch (e) {
    calHostSay(e.message, true);
  }
}

async function calHostSaveDomain() {
  const inp = document.getElementById('calHostDomain');
  if (!inp) return;
  const value = (inp.value || '').trim();
  if (!value) { calHostSay('Type your domain, for example calendar.yourbusiness.com', true); return; }
  try {
    CALHOST = await API.put('/calendar-host/custom-domain', { domain: value });
    calHostRender();
    if (CALHOST.custom_domain_status === 'pending') {
      calHostSay('Saved. Point a CNAME at ' + CALHOST.custom_domain_target + ', then press Check now.');
    } else {
      calHostSay('Saved.');
    }
  } catch (e) {
    calHostSay(e.message, true);
  }
}

async function calHostCheckDomain() {
  calHostSay('Checking that domain…');
  try {
    CALHOST = await API.post('/calendar-host/custom-domain/check', {});
    calHostRender();
    calHostSay(CALHOST.custom_domain_status === 'verified'
      ? 'Verified — that domain reaches this calendar.'
      : (CALHOST.custom_domain_last_error || 'Not reachable yet. Check the DNS record and try again.'),
      CALHOST.custom_domain_status !== 'verified');
  } catch (e) {
    calHostSay(e.message, true);
  }
}

function calHostRemoveDomain() {
  confirmThen('Remove the custom address from this calendar? It keeps answering at its system address.', async function () {
    try {
      CALHOST = await API.del('/calendar-host/custom-domain');
      calHostRender();
      calHostSay('Removed. Your calendar still answers at its system address.');
    } catch (e) {
      calHostSay(e.message, true);
    }
  });
}

async function loadCalendarTab() {
  loadCalendarHost();
  const el = document.getElementById('gcContent');
  if (!el) return;
  let d;
  try {
    d = await API.get('/google-calendar/status');
  } catch (e) {
    el.innerHTML = icErr('Could not read the calendar / Google link state', e.message);
    return;
  }
  GC.configured = !!(d && d.configured);
  GC.items = (d && d.items) || [];
  GC.loaded = true;
  gcRender();
}

function gcRender() {
  const el = document.getElementById('gcContent');
  if (!el) return;
  const rows = GC.items.map(c => {
    const badge = c.connected
      ? '<span class="badge badge-success">linked</span>' +
        '<div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(c.google_calendar_id || '') + '</div>'
      : '<span class="badge badge-muted">not linked</span>';
    let actions = '<button class="btn btn-primary btn-xs" data-gc="connect" data-id="' +
      escapeHtmlAttr(c.id) + '">Connect Google Calendar</button>' +
      ' <button class="btn btn-secondary btn-xs" data-gc="edit" data-id="' +
      escapeHtmlAttr(c.slug) + '">Edit</button>';
    if (c.connected) {
      actions += ' <button class="btn btn-secondary btn-xs" data-gc="sync" data-id="' +
        escapeHtmlAttr(c.id) + '">Sync now</button>';
    }
    // Per-calendar own address (kanban t_d4ac5433): the owner may give one calendar its own
    // subdomain; the account then becomes the first path segment of that calendar's URL.
    const ownAddress = c.subdomain
      ? '<code>' + escapeHtml(c.subdomain) + '</code>' +
        ' <button class="btn btn-ghost btn-xs" data-gc="clearsub" data-id="' + escapeHtmlAttr(c.slug) + '">Remove</button>'
      : '<button class="btn btn-secondary btn-xs" data-gc="setsub" data-id="' + escapeHtmlAttr(c.slug) + '">Give it its own address</button>';
    return [escapeHtml(c.name), '<code>' + escapeHtml(c.slug) + '</code>', badge, ownAddress, actions];
  });

  el.innerHTML = card('📅 Booking calendars &rarr; Google Calendar',
      '<p style="color:var(--text-secondary);margin:0">CoreSwift keeps the booking and mirrors it: each booking becomes ONE timed event in the connected Google Calendar, a cancellation or reschedule updates that same event, and the calendar\'s own busy time is taken out of the slots this page offers. ' +
      (GC.configured
        ? 'A Google OAuth client is stored on this account, so consent can start now.'
        : '<strong>No Google OAuth client is stored on this account yet.</strong> Add your client ID and secret under <em>Provider keys</em> in the ' +
          'Integration Center — the connect button will then print the exact redirect URI to register on your Google client.') +
      '</p>') +
    dataTable(['Calendar', 'Slug', 'Google Calendar', 'Own address', ''], rows,
      'No booking calendars yet — use “+ New Calendar” to create one.');
  gcBind(el);
}

function gcBind(root) {
  root.querySelectorAll('[data-gc]').forEach(b => {
    b.addEventListener('click', () => {
      const act = b.getAttribute('data-gc');
      const id = b.getAttribute('data-id');
      if (act === 'connect') gcConnect(id, b);
      else if (act === 'sync') gcSync(id, b);
      else if (act === 'edit') gcEditCalendar(id);
      else if (act === 'setsub') gcSetSubdomain(id);
      else if (act === 'clearsub') gcClearSubdomain(id);
    });
  });
}

// Per-calendar own address (kanban t_d4ac5433). The owner may give ONE calendar its own subdomain;
// the account then becomes the first path segment: <subdomain>.<app-domain>/<account>/<calendar>.
async function gcSetSubdomain(slug) {
  const dom = (CALHOST && CALHOST.system_domain) || 'your-app-domain';
  showModal('Give this calendar its own address',
    '<div class="form-group"><label>Address name</label>' +
    '<input type="text" id="gcSubName" placeholder="appointments" autocomplete="off">' +
    '<span class="form-hint">Letters, numbers and hyphens. That calendar then answers at ' +
    '<code>' + escapeHtml(dom) + '/&lt;your-account&gt;/' + escapeHtml(slug) + '</code>.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="gcSubSave">Save address</button>');
  const b = document.getElementById('gcSubSave');
  if (!b) return;
  b.addEventListener('click', async () => {
    const v = (document.getElementById('gcSubName').value || '').trim().toLowerCase();
    if (!v) { toast('Type the address name you want', 'error'); return; }
    b.disabled = true;
    try {
      const r = await API.put('/bookings/calendars/' + encodeURIComponent(slug) + '/subdomain', { subdomain: v });
      closeModal();
      toast('Saved. That calendar is now at ' + (r && r.url ? r.url : v) + '.', 'success');
      loadCalendarTab();
    } catch (e) { toast(e.message, 'error'); b.disabled = false; }
  });
}

async function gcClearSubdomain(slug) {
  if (!confirmThen('Remove this calendar\u2019s own address? It answers again as a page under your account address.')) return;
  try {
    await API.del('/bookings/calendars/' + encodeURIComponent(slug) + '/subdomain');
    toast('Removed. The calendar answers under your account address again.', 'success');
    loadCalendarTab();
  } catch (e) { toast('Could not remove: ' + e.message, 'error'); }
}

async function gcConnect(calendarId, btn) {
  const flow = document.getElementById('gcFlow');
  if (btn) btn.disabled = true;
  try {
    const d = await API.get('/google-calendar/connect-url?calendar_id=' + encodeURIComponent(calendarId));
    if (flow) {
      flow.innerHTML = card('🔗 Finish the Google handshake',
        '<p style="color:var(--text-secondary)">1. This deployment\'s callback URL — it must be registered byte-for-byte on your Google OAuth client:<br>' +
        '<code>' + escapeHtml(d.redirect_uri || '') + '</code></p>' +
        '<p style="color:var(--text-secondary)">2. Open the consent screen and approve. Google sends the browser back to CoreSwift, which stores the refresh token on this calendar.</p>' +
        '<a class="btn btn-primary btn-sm" href="' + escapeHtmlAttr(d.connect_url || '#') + '" target="_blank" rel="noopener">Open Google consent</a>');
    }
  } catch (e) {
    if (flow) flow.innerHTML = icErr('Google Calendar is not ready for this account', e.message);
    toast('Connect failed: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function gcSync(calendarId, btn) {
  const flow = document.getElementById('gcFlow');
  if (btn) btn.disabled = true;
  try {
    // ONE sync path (kanban t_49566d49): the mirror's own endpoint pushes each booking as a TIMED
    // event, keeps the event id so a reschedule updates rather than duplicates, and refreshes the
    // busy cache availability subtracts. The older bulk sync could only re-create events wholesale.
    const r = await API.post('/booking/calendars/' + encodeURIComponent(calendarId) + '/external-calendar', {});
    const p = (r && r.push) || {}, q = (r && r.pull) || {};
    const changed = (p.created || 0) + (p.updated || 0) + (p.removed || 0);
    toast('Sync complete — ' + changed + ' change(s), ' + (q.busy || 0) + ' busy event(s)', 'success');
    if (flow) {
      flow.innerHTML = card('🔄 Last sync',
        '<p style="color:var(--text-secondary);margin:0">pushed ' + (p.created || 0) +
        ' · updated ' + (p.updated || 0) + ' · removed ' + (p.removed || 0) +
        ' · failed ' + (p.failed || 0) + ' · busy read ' + (q.busy || 0) + '</p>');
    }
  } catch (e) {
    toast('Sync failed: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

function gcOpenNewCalendar() {
  showModal('New booking calendar',
    '<div class="form-group"><label>Name</label>' +
    '<input type="text" id="gcNewName" placeholder="Consults — Miami" autocomplete="off"></div>' +
    '<div class="form-group"><label>Slug</label>' +
    '<input type="text" id="gcNewSlug" placeholder="consults-miami" autocomplete="off">' +
    '<span class="form-hint">Used in the public booking URL; must be unique on this account.</span></div>' +
    '<div class="form-group"><label>Type</label>' +
    '<input type="text" id="gcNewType" value="generic" autocomplete="off"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="gcNewSave">Create calendar</button>');
  const b = document.getElementById('gcNewSave');
  if (b) b.addEventListener('click', async () => {
    const name = document.getElementById('gcNewName').value.trim();
    const slug = document.getElementById('gcNewSlug').value.trim();
    if (!name || !slug) { toast('Name and slug are required', 'error'); return; }
    b.disabled = true;
    try {
      await API.post('/bookings/calendars', {
        name: name, slug: slug,
        calendar_type: document.getElementById('gcNewType').value.trim() || 'generic'
      });
      closeModal(); toast('Calendar created', 'success'); await loadCalendarTab();
    } catch (e) { toast('Could not create: ' + e.message, 'error'); b.disabled = false; }
  });
}
TAB_LOADERS['calendar'] = loadCalendarTab;

// ── Bookings & slots (the `bookings` nav entry had no renderer) ─────────────
const BK = { calendars: [], slots: {}, bookings: [], error: '' };

function bookingsShell() {
  return pageHeader('Bookings', 'Slot inventory per calendar, and the bookings taken against it',
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'calendar\')">📅 Calendars</button>') +
    '<div id="bkCalendars"><div class="loading-wrap"><div class="spinner"></div> Loading calendars...</div></div>' +
    '<br><div id="bkBookings"><div class="loading-wrap"><div class="spinner"></div> Loading bookings...</div></div>';
}

async function loadBookingsTab() {
  const calEl = document.getElementById('bkCalendars');
  const bkEl = document.getElementById('bkBookings');
  if (!calEl || !bkEl) return;
  let cals = [];
  try { cals = famList(await API.get('/bookings/calendars'), 'calendars'); }
  catch (e) { calEl.innerHTML = icErr('Could not read your booking calendars', e.message); }
  BK.calendars = cals;
  for (let i = 0; i < cals.length; i++) {
    try { BK.slots[cals[i].slug] = famList(await API.get('/bookings/calendars/' + encodeURIComponent(cals[i].slug) + '/slots'), 'slots'); }
    catch (e) { BK.slots[cals[i].slug] = { __error: e.message }; }
  }
  if (cals.length) {
    calEl.innerHTML = cals.map(function (c) {
      const slots = BK.slots[c.slug];
      if (slots && slots.__error) {
        return card('📅 ' + escapeHtml(c.name) + ' — <code>' + escapeHtml(c.slug) + '</code>',
          icErr('Could not read the slot types', slots.__error), '');
      }
      const rows = (slots || []).map(function (s) {
        return [
          escapeHtml(s.slot_name || ''), String(s.total_slots == null ? '' : s.total_slots),
          String(s.filled_slots == null ? '' : s.filled_slots) + ' / ' + String(s.total_slots == null ? '' : s.total_slots),
          escapeHtml(String(s.default_duration_days == null ? '—' : s.default_duration_days)) + 'd',
          '<button class="btn btn-ghost btn-xs" onclick="bkAdjustSlots(\'' + escapeHtmlAttr(c.slug) + '\',\'' +
            escapeHtmlAttr(s.id) + '\',' + (s.total_slots == null ? 0 : s.total_slots) + ')">Set total slots</button>'
        ];
      });
      return card('📅 ' + escapeHtml(c.name) + ' — <code>' + escapeHtml(c.slug) + '</code>',
        '<p style="color:var(--text-secondary);margin:0">' + escapeHtml(c.calendar_type || 'generic') +
        (c.is_active === false ? ' · inactive' : '') + '</p>' +
        dataTable(['Slot type', 'Total', 'Filled', 'Duration', ''], rows,
          'No slot types on this calendar yet.'), '');
    }).join('<br>');
  } else if (cals.length === 0) {
    calEl.innerHTML = card('📅 Booking calendars',
      '<p style="color:var(--text-secondary);margin:0">No booking calendars yet — a calendar holds the opening times a client books against, and every booking is taken on it.</p>' +
      '<button type="button" class="btn btn-primary btn-sm" style="margin-top:10px" onclick="switchTab(\'booking\')">Create a booking calendar</button>', '');
  }

  let bookings = [];
  try { bookings = famList(await API.get('/bookings/bookings'), 'bookings'); }
  catch (e) { bkEl.innerHTML = icErr('Could not read bookings', e.message); return; }
  BK.bookings = bookings;
  bkEl.innerHTML = card('🗂 Bookings (' + bookings.length + ')',
    '<p style="color:var(--text-secondary);margin:0">Every booking taken against a slot. Cancelling frees the slot back into the calendar.</p>' +
    dataTable(['Business', 'Contact', 'Email', 'Dates', 'Status', 'Paid', ''],
      bookings.map(function (b) {
        return [
          escapeHtml(b.business_name || '—'),
          escapeHtml(b.contact_name || '—'),
          escapeHtml(b.contact_email || '—'),
          escapeHtml(String(b.start_date || '')) + ' → ' + escapeHtml(String(b.end_date || '')),
          b.status === 'cancelled'
            ? '<span class="badge badge-muted">cancelled</span>'
            : '<span class="badge badge-success">' + escapeHtml(b.status || '') + '</span>',
          escapeHtml(String(b.price_paid == null ? '—' : b.price_paid)) + ' ' + escapeHtml(b.currency || ''),
          // No Confirm button lives here on purpose: a booking is created ALREADY active by the public
          // checkout (src/bookings/handlers.rs writes status 'active'), so there is no held state to
          // confirm. The old POST /api/bookings/checkout route was retired for the same reason — a
          // control that can never appear, or a route no writer can feed, is a lie either way.
          b.status === 'cancelled' ? '' :
            '<button class="btn btn-ghost btn-xs" data-bk-view="' + escapeHtmlAttr(b.id) + '">Open</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="bkCancelBooking(\'' + escapeHtmlAttr(b.id) + '\')">Cancel</button>'
        ];
      }), 'No bookings yet.'), '');
}

function bkAdjustSlots(slug, slotId, current) {
  showModal('Slot inventory',
    '<div class="form-group"><label>Total slots</label>' +
    '<input type="number" id="bkSlots" value="' + current + '" min="0">' +
    '<span class="form-hint">Use -1 for unlimited.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="bkSlotsSave">Save</button>');
  const b = document.getElementById('bkSlotsSave');
  if (!b) return;
  b.addEventListener('click', async function () {
    const v = parseInt(document.getElementById('bkSlots').value, 10);
    if (isNaN(v)) { toast('Total slots must be a number', 'error'); return; }
    b.disabled = true;
    try {
      await API.patch('/bookings/calendars/' + encodeURIComponent(slug) + '/slots/' + encodeURIComponent(slotId), { total_slots: v });
      closeModal(); toast('Slot inventory updated', 'success'); loadBookingsTab();
    } catch (e) { toast('Could not update: ' + e.message, 'error'); b.disabled = false; }
  });
}

function bkCancelBooking(id) {
  confirmThen('Cancel this booking? The slot goes back on the calendar.', function () {
    API.post('/bookings/bookings/' + encodeURIComponent(id) + '/cancel', {})
      .then(function () { toast('Booking cancelled', 'success'); loadBookingsTab(); })
      .catch(function (e) { toast('Could not cancel: ' + e.message, 'error'); });
  });
}

// ── Bookings calendar edit (GET + PATCH /bookings/calendars/:slug) ──────────
async function gcEditCalendar(slug) {
  let c;
  try { c = await API.get('/bookings/calendars/' + encodeURIComponent(slug)); }
  catch (e) { toast('Could not read the calendar: ' + e.message, 'error'); return; }
  showModal('Edit booking calendar',
    '<div class="form-group"><label>Name</label><input type="text" id="gcEditName" value="' + escapeHtmlAttr(c.name || '') + '"></div>' +
    '<div class="form-group"><label>Description</label><textarea rows="3" id="gcEditDesc">' + escapeHtml(c.description || '') + '</textarea></div>' +
    '<div class="form-group"><label>Slug</label><input type="text" readonly value="' + escapeHtmlAttr(c.slug || '') + '">' +
    '<span class="form-hint">The slug is the public booking URL and cannot be changed here.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="gcEditSave">Save</button>');
  const b = document.getElementById('gcEditSave');
  if (!b) return;
  b.addEventListener('click', async function () {
    const name = String(document.getElementById('gcEditName').value || '').trim();
    if (!name) { toast('Name is required', 'error'); return; }
    b.disabled = true;
    try {
      await API.patch('/bookings/calendars/' + encodeURIComponent(slug),
        { name: name, description: String(document.getElementById('gcEditDesc').value || '') });
      closeModal(); toast('Calendar updated', 'success'); await loadCalendarTab();
    } catch (e) { toast('Could not save: ' + e.message, 'error'); b.disabled = false; }
  });
}
TAB_RENDERERS['bookings'] = bookingsShell;
TAB_LOADERS['bookings'] = loadBookingsTab;

// The delay queue is the "If-Not-Then" engine, so it lives on the TENANT Rules tab.
// (It first went on `monitoring` — that entry is in ADMIN_MENU, platform operators only, so a
// customer could never reach the panel. Measured: the nav entry is absent for a tenant token.)
(function () {
  const rulesShell0 = TAB_RENDERERS['rules'];
  const rulesLoad0 = TAB_LOADERS['rules'];
  if (rulesShell0) {
    TAB_RENDERERS['rules'] = function () {
      return rulesShell0() + '<br><div id="ruleScheduled"></div>';
    };
  }
  TAB_LOADERS['rules'] = async function () {
    if (rulesLoad0) { try { await rulesLoad0(); } catch (e) { /* the panel below still renders */ } }
    ruleLoadScheduled();
  };
})();

// ── Account switcher (top bar) ── (2026-11-12)
// The five /api/workspaces routes (list/create/rename/set-default/delete) plus the new
// POST /api/workspaces/:id/switch live HERE, in the top-bar menu next to the plan badge — never in
// the side menu. Every rule is the SERVER's and is printed in its own words: one account always
// remains, a duplicate name is refused, the first account is the default, deleting the default
// promotes the oldest remaining one, the account you are signed into cannot be deleted, a
// portfolio business cannot be deleted, and a plan that declares max_workspaces refuses with its
// 402 sentence. A member sees Switch + Add; an owner/admin also sees Rename / Delete / Make default.
const WS = { items: [], current: null, busy: false, biz: [] };

const BK_TYPES = [
  { id: 'appointment', icon: '🗓️', title: 'Appointment times',
    blurb: 'One-to-one meetings from your open hours. A Calendly replacement — you set the hours, the length and the padding.' },
  { id: 'inventory', icon: '📰', title: 'Dated slots for sale',
    blurb: 'Individually priced positions for fixed dates — newsletter placements, ad spots. Generate a whole quarter at once.' },
  { id: 'date_range', icon: '🏷️', title: 'A date range',
    blurb: 'A span of days at a day rate — a featured listing, a rental, equipment on hire.' },
  { id: 'multi_day', icon: '🔨', title: 'A multi-day project',
    blurb: 'A job that spans several OPEN days — closed days are skipped, priced per day.' },
  { id: 'service_call', icon: '🚐', title: 'Service calls and dispatch',
    blurb: 'Crew visits: a time is offered only when a crew with the right skill is free, including travel time.' }
];

if (typeof BK === 'object' && BK && !('wsHosts' in BK)) BK.wsHosts = null;

function bkMoney(cents) {
  const n = (cents || 0) / 100;
  return '$' + n.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

function bkSlug(v) {
  return (v || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 60);
}

function bkTypeWords(kind) {
  return ({ appointment: 'Appointment times', inventory: 'Dated slots', date_range: 'Date range', multi_day: 'Multi-day project', service_call: 'Service calls' })[kind] || kind;
}

async function bkCall(method, path, body) {
  return dmCall(method, '/booking' + path, body);
}

function bkFlash(msg, ok) {
  const el = document.getElementById('bkFlash');
  if (!el) return;
  el.textContent = msg;
  el.className = 'bk-flash ' + (ok === false ? 'bad' : 'good');
  setTimeout(function () { el.textContent = ''; }, 6000);
}

async function bkInit() {
  try {
    // The address gate below is decided by CALHOST.confirmed; load it before the first paint so a
    // brand-new account sees "choose your address" instead of a create button that will refuse.
    if (!CALHOST) {
      try { CALHOST = await API.get('/calendar-host'); } catch (_) { /* the gate is simply not shown */ }
    }
    if (!window.BK_WS) {
      try {
        // The caller's OWN account slug. This asked for `GET /account/profile`, a route that
        // does not exist: the account router's `/:id` matches it and the handler tries to parse
        // "profile" as a UUID, so the server answered 400 ("UUID parsing failed: invalid
        // character: found `p` at 0") and BK_WS stayed EMPTY on every visit. The cost was visible
        // on this very screen: the owner's own calendar address was never shown, and the shared
        // link silently degraded to the one-segment form the calendar cannot disambiguate.
        // `GET /account` IS the real surface — it carries the account's `slug` — and the signed
        // in account id picks the caller's own row even for a platform admin, whose list holds
        // every tenant.
        const accRes = await dmCall('GET', '/account');
        const accRows = (accRes && accRes.accounts) || [];
        const myId = (STATE.user && STATE.user.account_id) || '';
        const mine = myId ? accRows.filter(function (a) { return String(a.id) === String(myId); })[0] : null;
        const accRow = mine || (accRows.length === 1 ? accRows[0] : null);
        window.BK_WS = (accRow && (accRow.slug || accRow.tenant_slug)) || '';
      } catch (e) { /* the address simply is not shown */ }
    }
    const res = await bkCall('GET', '/calendars');
    BK.list = (res && res.calendars) ? res.calendars : (Array.isArray(res) ? res : []);
    if (BK.current) {
      const still = BK.list.find(function (c) { return c.id === BK.current; });
      if (still) await bkOpenDetail(BK.current, true); else BK.current = null;
    }
  } catch (e) {
    document.getElementById('bkWrap').innerHTML =
      '<div class="empty-state"><p class="muted">Could not load calendars — ' + escapeHtml(e.message) + '</p></div>';
    return;
  }
  bkRender();
}

function bkRender() {
  const wrap = document.getElementById('bkWrap');
  if (!wrap) return;
  wrap.innerHTML = addrCardHtml() + bkCreatePanel() + (BK.current ? bkDetailPanel() : bkListPanel());
  // Fill the live verdict for the proposed name without waiting for a keystroke.
  if (document.getElementById('addrName')) addrPreview();
}

function bkCreatePanel() {
  const cards = BK_TYPES.map(function (t) {
    const on = BK.type === t.id;
    return '<button type="button" class="bk-type' + (on ? ' on' : '') + '" onclick="bkPickType(\'' + t.id + '\')">' +
      '<span class="bk-type-ico">' + t.icon + '</span>' +
      '<span class="bk-type-title">' + t.title + '</span>' +
      '<span class="bk-type-blurb">' + t.blurb + '</span>' +
      (on ? '<span class="bk-tick">✓</span>' : '') +
      '</button>';
  }).join('');
  // THE ADDRESS COMES FIRST (David, 2026-12-09). Until it is chosen this button is disabled AND
  // says why, instead of failing after the form has been filled in.
  const needsAddress = !!(CALHOST && CALHOST.confirmed === false);
  return '' +
    '<div class="card" style="margin-bottom:18px">' +
      '<h3 style="margin-top:0">New calendar</h3>' +
      '<p class="muted" style="margin-top:-6px">Pick what this calendar is. The type decides how openings appear — you can add another calendar of a different type any time.</p>' +
      '<div class="bk-types">' + cards + '</div>' +
      '<div class="bk-form">' +
        '<label>Name<input id="bkName" placeholder="Consultations" oninput="document.getElementById(\'bkSlug\').value=bkSlug(this.value)"></label>' +
        '<label>Web address<input id="bkSlug" placeholder="consultations"><span class="muted" id="bkSlugHint">used in the public link</span></label>' +
        '<label>Time zone<input id="bkTz" value="America/New_York"></label>' +
        '<label>Hold for (minutes)<input id="bkHold" type="number" value="30" min="1" max="240"></label>' +
      '</div>' +
      '<button class="btn btn-primary"' + (needsAddress ? ' disabled style="opacity:.55;cursor:not-allowed" title="Choose your address first"' : ' onclick="bkCreate()"') + '>Create calendar</button>' +
      (needsAddress ? '<div class="muted" style="margin-top:6px">Choose your address above first — a calendar needs a public link you are happy to hand out.</div>' : '') +
      '<span class="bk-flash" id="bkFlash"></span>' +
    '</div>';
}

function bkPickType(id) { BK.type = id; bkRender(); }

async function bkCreate() {
  const name = (document.getElementById('bkName').value || '').trim();
  const slug = (document.getElementById('bkSlug').value || '').trim();
  if (!name || !slug) { bkFlash('A name and a web address are both needed.', false); return; }
  try {
    const cal = await bkCall('POST', '/calendars', {
      name: name, slug: slug, kind: BK.type,
      timezone: (document.getElementById('bkTz').value || 'America/New_York').trim(),
      hold_minutes: parseInt(document.getElementById('bkHold').value, 10) || 30
    });
    BK.current = cal.id;
    await bkInit();
    bkFlash('Calendar created.');
  } catch (e) { bkFlash(e.message, false); }
}

function bkListPanel() {
  if (!BK.list.length) {
    return '<div class="card"><div class="empty-state"><p class="muted">No calendars yet. Create one above — clients see nothing until you do.</p></div></div>';
  }
  const rows = BK.list.map(function (c) {
    return '<tr onclick="bkOpen(\'' + c.id + '\')" style="cursor:pointer">' +
      '<td><strong>' + escapeHtml(c.name) + '</strong><div class="muted" style="font-size:12px">/' + escapeHtml(c.slug) + '</div></td>' +
      '<td><span class="badge">' + bkTypeWords(c.kind) + '</span></td>' +
      // CAN A CUSTOMER BOOK IT, on the list (2026-12-02): the detail screen answered this and the list
      // did not, so a calendar offering nothing read exactly like a working one. The server resolves it
      // with the same predicate the detail screen uses, so the two cannot disagree.
      (function () {
        if (c.bookable_now) {
          return '<td><span class="badge" style="background:#059669;color:#fff">Bookable now</span></td>';
        }
        var needs = (c.readiness_needs && c.readiness_needs.length) ? c.readiness_needs.join(' and ') : '';
        return '<td><span class="badge" style="background:#b45309;color:#fff">Not bookable</span>' +
          (needs ? '<div class="muted" style="font-size:12px;margin-top:2px">needs ' + escapeHtml(needs) + '</div>' : '') +
          '</td>';
      })() +
      // WHICH WORKSPACE (2026-11-23): calendars belong to one, and an account with a calendar per
      // newsletter is unreadable without it.
      '<td class="muted">' + escapeHtml(c.workspace_name || 'Default account') + '</td>' +
      '<td>' + escapeHtml(c.currency || 'usd').toUpperCase() + '</td>' +
      '<td class="muted">' + escapeHtml(c.timezone || '') + '</td>' +
      '<td style="text-align:right;white-space:nowrap">' +
        '<button class="btn btn-secondary btn-sm" onclick="event.stopPropagation();bkCloneOpen(\'' + c.id + '\')">Copy</button> ' +
        '<button class="btn btn-secondary btn-sm" onclick="event.stopPropagation();bkOpen(\'' + c.id + '\')">Open</button></td></tr>';
  }).join('');
  return bkHostPanel() +
    '<div class="card"><table class="table"><thead><tr><th>Calendar</th><th>Type</th><th>Can clients book?</th><th>Account</th><th>Currency</th><th>Time zone</th><th></th></tr></thead><tbody>' + rows + '</tbody></table></div>';
}

/* COPY A CALENDAR — ASK THE TWO THINGS THAT MAKE THE COPY USEFUL (David, 2026-11-23).
 *
 * "if a user clicks on clone a calendar this should be another thing to say which account as well as
 * a rename so it's just not a clone hyphen."
 *
 * So the dialog asks for a NAME (pre-filled with the source's, so one word makes it distinct), shows the
 * WEB ADDRESS that name produces — every word joined by a hyphen, exactly as typed, because that address
 * becomes the public link — and asks WHICH WORKSPACE the copy belongs to, defaulting to the source's own.
 * The address field stays editable: the server takes what the owner saw and only derives one if it is
 * left empty.
 *
 * What is copied is stated on the dialog rather than discovered afterwards: hours, resources, prices,
 * bundles, tags, lists, notification emails and reminders yes; bookings, orders and the Google mirror no.
 */
function bkCloneOpen(id) {
  const src = BK.list.filter(function (c) { return c.id === id; })[0];
  if (!src) return;
  const items = (WS && WS.items) ? WS.items : [];
  const defWs = src.workspace_id || (WS && WS.current && WS.current.id) || (items[0] && items[0].id) || '';
  const opts = items.length
    ? items.map(function (w) {
        return '<option value="' + w.id + '"' + (String(w.id) === String(defWs) ? ' selected' : '') + '>' +
          escapeHtml(w.name) + (w.is_default ? ' (default)' : '') + '</option>';
      }).join('')
    : '<option value="">Default account</option>';
  showModal('Copy &ldquo;' + escapeHtml(src.name) + '&rdquo;',
    '<div class="form-group"><label for="bkCloneName">New name</label>' +
      '<input id="bkCloneName" value="' + escapeHtml(src.name) + '" oninput="bkCloneSync()"></div>' +
    '<div class="form-group"><label for="bkCloneSlug">Web address</label>' +
      '<input id="bkCloneSlug" value="' + escapeHtml(bkSlug(src.name)) + '">' +
      '<span class="muted">Each word joined by a hyphen — this is the public link, and you can edit it.</span></div>' +
    '<div class="form-group"><label for="bkCloneWs">Account</label>' +
      '<select id="bkCloneWs">' + opts + '</select>' +
      '<span class="muted">The copy lands in this account; the original stays where it is.</span></div>' +
    '<p class="muted" style="margin:10px 0 0">Copied: hours, resources, prices, bundles, tags, lists, ' +
      'notification emails and reminders. Not copied: bookings, orders and the Google Mirror.</p>',
    '<button class="btn btn-secondary" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="bkCloneDo(\'' + id + '\')">Copy calendar</button>', true);
}

/* The address follows the name as it is typed: one hyphen between each word. */
function bkCloneSync() {
  const n = document.getElementById('bkCloneName');
  const s = document.getElementById('bkCloneSlug');
  if (n && s) s.value = bkSlug(n.value);
}

async function bkCloneDo(id) {
  const name = ((document.getElementById('bkCloneName') || {}).value || '').trim();
  const slug = ((document.getElementById('bkCloneSlug') || {}).value || '').trim();
  const wsEl = document.getElementById('bkCloneWs');
  const wid = wsEl ? wsEl.value : '';
  if (!name) { bkFlash('Give the copy its own name — that is what stops it being "clone".', false); return; }
  const btn = document.querySelector('#modalContainer .btn-primary');
  if (btn) { btn.disabled = true; btn.textContent = 'Copying…'; }
  try {
    const r = await bkCall('POST', '/calendars/' + encodeURIComponent(id) + '/clone', {
      name: name, slug: slug, workspace_id: wid || undefined
    });
    closeModal();
    await bkInit();
    bkFlash('Copied into ' + (r.workspace_name || 'the account') + ' as “' + r.name + '”.', true);
    // Land on the copy: the owner should see what arrived, not hunt for it in the list.
    await bkOpen(r.id);
  } catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Copy calendar'; }
    bkFlash(e.message, false);
  }
}

async function bkOpen(id) {
  BK.current = id;
  await bkOpenDetail(id, true);
  bkRender();
  // Paint the "can a customer book this" verdict with the screen, not after it: the list is the first
  // thing an owner needs and it must not wait behind the slot and order reads below.
  await bkPaintReadiness(id);
  await bkLoadConfirmation();
  await bkLoadRedirects();
  await bkLoadNotify();
  await bkLoadOpenSlots();
  await bkLoadOrders();
  await bkLoadMirror(id);
}

async function bkOpenDetail(id, quiet) {
  try {
    BK.detail = await bkCall('GET', '/calendars/' + id);
    await bkLoadFormFields();
    if (!quiet) bkRender();
  } catch (e) { bkFlash(e.message, false); }
}

/* CAN A CUSTOMER BOOK THIS RIGHT NOW (David, 2026-11-20): a calendar with no resource, or no hours,
 * is a public link that offers nothing — and from the owner's side that reads as a broken product.
 * The server answers what a customer would actually find, and this renders it as a numbered list. */
async function bkPaintReadiness(calId) {
  const el = document.getElementById('bkReady');
  if (!el) return;
  let r = null;
  try { r = await API.get('/booking/calendars/' + encodeURIComponent(calId) + '/readiness'); } catch (e) { r = null; }
  if (!r || !r.checks) { el.innerHTML = ''; return; }
  const ticks = r.checks.map(function (c, i) {
    return '<div style="display:flex;gap:10px;padding:8px 0;border-top:1px solid rgba(128,128,128,.18)">' +
      '<div style="flex:0 0 22px;font-weight:700;color:' + (c.done ? '#059669' : '#b45309') + '">' + (c.done ? '&#10003;' : (i + 1)) + '</div>' +
      '<div style="flex:1"><strong>' + escapeHtml(c.label) + '</strong>' +
        '<div style="font-size:12.5px;opacity:.85;margin-top:2px">' + escapeHtml(c.detail || '') + '</div>' +
        (c.done ? '' : '<div style="font-size:12px;opacity:.75;margin-top:2px">' + escapeHtml(c.action || '') + '</div>') +
      '</div></div>';
  }).join('');
  el.innerHTML = '<div class="card" style="margin-bottom:16px;border-left:3px solid ' + (r.bookable_now ? '#059669' : '#f59e0b') + '">' +
    '<strong>' + (r.bookable_now ? 'A client can book this now' : 'Not bookable yet — this is what is missing') + '</strong>' +
    '<div style="font-size:12.5px;opacity:.8;margin-top:2px">' +
    (r.bookable_now ? 'The public link below offers real appointments or positions.' : 'The public link below opens and offers nothing, which looks like a broken site to a client.') +
    '</div>' + ticks + '</div>';
}

/* WHAT THE CUSTOMER'S CONFIRMATION SAYS (ZaarHub, 2026-11-24).
 *
 * "Is a confirmation email sent to the customer when they book today? If yes, what sends it and where is
 * its wording configured?" It was invisible: the message came from the built-in default, so the account
 * had no template to point at and no way to see or change the words. This shows the message the mailer
 * really produces — rendered by the server through the same path a send uses — and lets the account keep
 * its own wording. */
function bkConfirmationPanel() {
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">The confirmation email your client gets</h3>' +
    '<div id="bkConfBody"><p class="muted">Loading&hellip;</p></div></div>';
}

async function bkLoadConfirmation() {
  const box = document.getElementById('bkConfBody');
  if (!box) return;
  try {
    const r = await API.get('/booking/calendars/' + encodeURIComponent(BK.current) + '/confirmation-email');
    const own = r.override || {};
    box.innerHTML =
      '<p class="muted" style="margin-top:-6px">' +
        (r.sends_to_customer
          ? 'Sent automatically when a booking is confirmed. This is the message a client actually receives.'
          : 'This calendar is set NOT to email the client. The wording below is what it would send if you switch it on.') +
        (r.has_own_wording ? ' <strong>Your own wording is in use.</strong>' : ' <strong>The built-in wording is in use.</strong>') +
      '</p>' +
      '<h4 style="margin:14px 0 6px">Subject</h4>' +
      '<input id="bkConfSubject" value="' + escapeHtml(own.subject != null ? own.subject : r.effective.subject) + '">' +
      '<h4 style="margin:14px 0 6px">Body</h4>' +
      '<textarea id="bkConfBodyText" rows="16" style="width:100%;font-family:ui-monospace,monospace;font-size:12.5px">' +
        escapeHtml(own.body != null ? own.body : r.effective.body) + '</textarea>' +
      '<p class="muted" style="font-size:12px">Leave the body empty and save to go back to the built-in wording. ' +
        'You can use: ' + (r.merge_fields || []).map(function (m) { return '<code>' + escapeHtml(m) + '</code>'; }).join(' ') + '</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px">' +
        '<button class="btn btn-primary btn-sm" onclick="bkSaveConfirmation()">Save my wording</button>' +
        '<button class="btn btn-secondary btn-sm" onclick="bkShowConfirmationNow()">Show what it sends right now</button>' +
        (r.has_own_wording ? '<button class="btn btn-secondary btn-sm" onclick="bkResetConfirmation()">Back to the built-in wording</button>' : '') +
      '</div>' +
      '<div id="bkConfFlash" class="bk-flash"></div>' +
      '<div id="bkConfPreview" style="margin-top:12px"></div>';
  } catch (e) {
    box.innerHTML = '<p class="muted">Could not read the confirmation email: ' + escapeHtml(e.message) + '</p>';
  }
}

async function bkSaveConfirmation() {
  const flash = document.getElementById('bkConfFlash');
  const say = function (m, ok) { if (flash) { flash.textContent = m; flash.className = 'bk-flash ' + (ok === false ? 'bad' : 'good'); } };
  try {
    const subject = (document.getElementById('bkConfSubject') || {}).value || '';
    const body = (document.getElementById('bkConfBodyText') || {}).value || '';
    const r = await API.put('/booking/calendars/' + encodeURIComponent(BK.current) + '/confirmation-email',
      { subject: subject, body: body });
    await bkLoadConfirmation();
    say(r.restored_default ? 'Back to the built-in wording.' : 'Saved — new bookings use this wording.', true);
  } catch (e) { say(e.message, false); }
}

async function bkResetConfirmation() {
  try {
    await API.put('/booking/calendars/' + encodeURIComponent(BK.current) + '/confirmation-email',
      { subject: '', body: '' });
    await bkLoadConfirmation();
  } catch (e) { bkFlash(e.message, false); }
}

async function bkShowConfirmationNow() {
  const box = document.getElementById('bkConfPreview');
  if (!box) return;
  box.innerHTML = '<p class="muted">Rendering&hellip;</p>';
  try {
    const r = await API.get('/booking/calendars/' + encodeURIComponent(BK.current) + '/confirmation-email');
    box.innerHTML = '<h4>As the mailer produces it</h4>' +
      '<p><strong>Subject:</strong> ' + escapeHtml(r.effective.subject) + '</p>' +
      '<pre style="white-space:pre-wrap;font-size:12.5px;background:rgba(128,128,128,.08);padding:12px;border-radius:8px">' +
      escapeHtml(r.effective.body) + '</pre>';
  } catch (e) { box.innerHTML = '<p class="muted">' + escapeHtml(e.message) + '</p>'; }
}

function bkDetailPanel() {
  const d = BK.detail || {};
  const cal = d.calendar || d;
  const res = d.resources || [];
  const bundles = d.bundles || [];

  let html = '<div id="bkReady"></div>' +
    '<div class="card" style="margin-bottom:18px">' +
    '<button class="btn btn-secondary btn-sm" onclick="bkBack()">← All calendars</button>' +
    '<h3 style="margin:12px 0 4px">' + escapeHtml(cal.name) + '</h3>' +
    '<p class="muted" style="margin:0">' + bkTypeWords(cal.kind) + ' · ' + escapeHtml(cal.timezone || '') + ' · holds ' + (cal.hold_minutes || 30) + ' min</p>' +
    '<p style="margin:10px 0 0"><strong>Public link:</strong> <a href="' + bkFullLink(cal.slug) + '" target="_blank" rel="noopener">' + bkFullLink(cal.slug) + '</a></p>' +
    // THIS CALENDAR'S OWN NAME AND ADDRESS (ZaarHub, 2026-11-23). "Save name" on the Calendar screen
    // changes the ACCOUNT's address; a calendar's web address could only be set when it was created,
    // which is why renaming one looked impossible. Both are editable here, together.
    '<div class="bk-form" style="margin-top:10px">' +
      '<label>Calendar name<input id="bkCalName" value="' + escapeHtml(cal.name) + '"></label>' +
      '<label>Sponsor tag<input id="bkCalSponsorTag" value="' + escapeHtml(cal.sponsor_tag || '') + '" placeholder="Palm Bay - Sponsor">' +
        '<span class="muted" style="font-weight:400">One tag, for compatibility. For several tags, categories and lists use “Edit capture settings” below. Must be a tag that already exists here. Blank means no tag.</span></label>' +
      '<label>Web address<input id="bkCalSlug" value="' + escapeHtml(cal.slug) + '">' +
        '<span class="muted" style="font-weight:400">Letters, numbers and dashes. Changing it stops the OLD address working — links already published will 404.</span></label>' +
    '</div>' +
    '<button class="btn btn-secondary btn-sm" onclick="bkSaveCalAddress()">Save name and address</button>' +
    '<span class="bk-flash" id="bkCalAddrFlash"></span>' +
    (bkSharedLink(cal.slug) !== bkFullLink(cal.slug)
      ? '<p class="muted" style="margin:4px 0 0;font-size:12px">Also: <a href="' + bkSharedLink(cal.slug) + '" target="_blank" rel="noopener">' + bkSharedLink(cal.slug) + '</a> — the same calendar, and the link to publish if this name might be used by another account.</p>'
      : '') +
    (bkWsLink(cal.slug)
      ? '<p class="muted" style="margin:4px 0 0;font-size:12px">On your own account address: <code>' + bkWsLink(cal.slug) + '</code></p>'
      : '') +
    '<span class="bk-flash" id="bkFlash"></span>' +
    bkEmbedPanel(cal.slug) + '</div>';

  // WHAT A BOOKING DOES TO THE CRM — beside the name/address settings, because it is the other half of
  // "what this calendar captures". The single Sponsor-tag field above stays visible (it still works and
  // still shows), but this is where many tags, whole categories and lists live.
  html += '<div class="card" style="margin-top:10px"><div class="card-body">'
    + '<strong>Tags, categories and lists for every booking</strong>'
    + '<p class="muted" style="margin:4px 0 8px;font-size:12px">A booking can apply several tags (the product, the city, a lead grade) and put the person on several lists at once.</p>'
    + '<button class="btn btn-secondary btn-sm" onclick="bkCaptureOpen(\'' + cal.id + '\')">Edit capture settings</button>'
    + '<div id="bkCaptureBox" style="display:none;margin-top:10px"></div>'
    + '</div></div>';
  html += bkThemePanel(cal);
  html += bkRulesPanel(cal);
  // CARD 19 REMAINDER (kanban t_506b5608): its own After booking settings, the waiting list and
  // the private crew links.
  html += bkAfterBookingPanel(cal);
  html += bkWaitingPanel(cal);
  html += bkCrewPanel(cal);
  setTimeout(function () { bkLoadWaiting(); bkLoadCrew(); }, 0);
  // kanban t_1064fdee (Card 19): the calendar in the automation dropdown, right beside its rules.
  html += bkAutomationPanel(cal);
  setTimeout(function () { bkLoadAuto(cal.id); }, 0);
  html += bkRedirectPanel();
  html += bkPayPanel(cal);
  setTimeout(bkLoadPayWire, 0);
  html += bkResourcePanel(res, cal.kind);
  html += bkFormPanel();
  html += bkManualPanel(res);
  if (cal.kind === 'appointment' || cal.kind === 'multi_day' || cal.kind === 'service_call') html += bkHoursPanel();
  // ONLY AN INVENTORY CALENDAR HAS DATED POSITIONS TO GENERATE (2026-12-10). An appointment is
  // booked from weekly hours and a date-range calendar is booked by picking a start and an end
  // date, so the generator panel offered a button the server refuses ("slots can only be generated
  // on inventory calendars") on the kind where it could never work. date_range now says what it
  // actually does instead of showing a dead button.
  if (cal.kind === 'inventory') { html += bkSlotsPanel(res); setTimeout(bkLoadSlotInventory, 0); }
  if (cal.kind === 'date_range') html += bkDateRangePanel();
  html += bkBundlePanel(bundles);
  html += bkNotifyPanel();
  // The message a customer receives, beside the settings that decide who hears about a booking.
  html += bkConfirmationPanel();
  html += bkMirrorPanel(cal);
  html += bkOrdersPanel();
  return html;
}


// THE CALENDAR IN THE AUTOMATION DROPDOWN (kanban t_1064fdee, Card 19).
//
// Automations pick a calendar BY NAME from the account's own list and save its ID — a calendar
// created here is in the dropdown at once, with nothing else to set up. These buttons open the
// automation builder already set to this calendar.
function bkAutomationPanel(cal) {
  const btn = (trigger, label) => '<button class="btn btn-secondary btn-sm" onclick="bkAutoNew(\'' + cal.id + '\',\'' + trigger + '\')">' + label + '</button>';
  return '<div class="card" style="margin-top:10px"><div class="card-body">' +
    '<h3 style="margin-top:0">Use it in automations</h3>' +
    '<p class="muted" style="margin:2px 0 8px;font-size:12px">The automation builder lists this calendar by name and saves the calendar itself, never its web address — so renaming it keeps every link right, and switching it off pauses those automations instead of sending a dead link.</p>' +
    '<div id="bkAutoList" class="muted" style="font-size:12px">Loading…</div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px">' +
      btn('AppointmentBooked', 'Send this calendar&#39;s link when someone books') +
      btn('BookingRescheduled', 'When a booking is rescheduled') +
      btn('BookingCanceled', 'When a booking is cancelled') +
      btn('BookingNoShow', 'When someone misses their time') +
      btn('BookingCompleted', 'When the appointment is done') +
    '</div>' +
  '</div></div>';
}

function bkAutoNew(calendarId, trigger) {
  if (typeof openNewRuleWithPreset !== 'function') {
    toast('Open the Automations screen to add one', 'info');
    return;
  }
  openNewRuleWithPreset({ trigger_type: trigger, trigger_config: { calendar_id: calendarId }, action_type: 'SendCalendarLink', calendar_id: calendarId });
}

async function bkLoadAuto(calId) {
  const el = document.getElementById('bkAutoList');
  if (!el) return;
  try {
    const res = await API.get('/automation/rules');
    const rules = (res && res.rules) || [];
    const mine = rules.filter(function (r) {
      const tc = r.trigger_config || {}, ac = r.action_config || {};
      return tc.calendar_id === calId || ac.calendar_id === calId;
    });
    if (!mine.length) {
      el.innerHTML = 'No automation uses this calendar yet.';
      return;
    }
    el.innerHTML = mine.map(function (r) {
      const paused = r.paused_reason ? ' <span style="color:var(--error)">paused — ' + escapeHtml(r.paused_reason) + '</span>' : '';
      return '<div>' + escapeHtml(r.name || '') + ' · ' + (r.is_active === false ? 'draft' : 'active') + paused + '</div>';
    }).join('');
  } catch (e) {
    el.innerHTML = 'Could not read the automations just now.';
  }
}

function bkFullLink(slug) {
  // The booking subdomain on the account's OWN main domain (e.g.
  // https://booking.swiftsoftware.net/b/demo) is the customer-facing link; the shared host
  // below is only the fallback for an account that has no main-domain booking host.
  // `/b/<slug>` is the booking SPA door on all six main-domain booking vhosts (`/book/<x>` is the
  // XRide dispatch quote route on booking.xridedrivers.com and 404s for a calendar slug).
  if (CALHOST && CALHOST.booking_host) {
    return 'https://' + CALHOST.booking_host + '/b/' + slug;
  }
  return 'https://booking.coreswiftcrm.com/book/' + slug;
}

/* The addresses this calendar answers on. The SHARED one carries the account in the path, because
 * a calendar's name is unique per account and two owners may hold the same name — so that link is
 * the safe one to publish, and it always resolves. */
function bkWsLink(slug) {
  var ws = (BK_WS || '');
  return ws ? 'https://' + ws + '.coreswiftcrm.com/b/' + slug : '';
}
function bkSharedLink(slug) {
  var ws = (BK_WS || '');
  return ws
    ? 'https://booking.coreswiftcrm.com/b/' + ws + '/' + slug
    : 'https://booking.coreswiftcrm.com/book/' + slug;
}

/* Where the calendar can be put on the customer's own website. Two snippets, both copy-paste, both
 * driven by one script served from the booking address so nothing can go stale. */
function bkEmbedPanel(slug) {
  var inline = '<div id="my-bookings"></div>\n<script src="https://booking.coreswiftcrm.com/embed.js"\n        data-calendar="' + slug + '"\n        data-mode="inline"\n        data-target="my-bookings"></' + 'script>';
  var popup = '<script src="https://booking.coreswiftcrm.com/embed.js"\n        data-calendar="' + slug + '"\n        data-mode="popup"\n        data-label="Book a call"></' + 'script>';
  function box(title, hint, code, id) {
    return '<div style="margin-top:12px">' +
      '<div style="display:flex;justify-content:space-between;align-items:center;gap:8px">' +
      '<strong style="font-size:13px">' + title + '</strong>' +
      '<button class="btn btn-secondary btn-sm" onclick="bkCopy(\'' + id + '\')">Copy</button></div>' +
      '<p class="muted" style="margin:2px 0 6px;font-size:12px">' + hint + '</p>' +
      '<textarea id="' + id + '" readonly rows="4" style="width:100%;font-family:ui-monospace,Menlo,monospace;font-size:11.5px;' +
      'border:1px solid #e2e8f0;border-radius:8px;padding:8px;background:#f8fafc;color:#0f172a">' + escapeHtml(code) + '</textarea></div>';
  }
  return '<div style="margin-top:16px;border-top:1px dashed #e2e8f0;padding-top:12px">' +
    '<strong>Put this calendar on a website</strong>' +
    '<p class="muted" style="margin:4px 0 0;font-size:12px">Paste either snippet on any page. The calendar keeps its own address, so the client\'s site never handles a booking or a card.</p>' +
    box('Inline — sits in the page', 'The frame resizes itself as the client filters or picks.', inline, 'bkCodeInline') +
    box('Popup — floats over the page', 'A button in the corner opens the calendar in a modal, so the visitor never leaves what they were reading.', popup, 'bkCodePopup') +
    '</div>';
}

function bkCopy(id) {
  var el = document.getElementById(id);
  if (!el) return;
  el.select();
  try { document.execCommand('copy'); bkFlash('Snippet copied.'); }
  catch (e) { bkFlash('Select the text and copy it.', false); }
}

/* The calendar's look: what the owner's customers see. Stored in settings.theme, validated on the
 * server (colours must be hex, the font must be one of the listed stacks), and applied by the public
 * page as CSS variables. */
function bkThemePanel(cal) {
  var t = (cal.settings && cal.settings.theme) || {};
  var inherit = !t.brand;
  var fonts = [['system','System sans'],['inter','Inter'],['rounded','Rounded'],['geometric','Geometric'],
               ['humanist','Humanist'],['serif','Serif'],['mono','Monospace']];
  var schemes = [['monochromatic','Monochromatic — one hue, stepped lightness'],
                 ['analogous','Analogous — a neighbouring hue for highlights']];
  var patterns = [['none','None'],['dots','Dots'],['grid','Grid'],['diagonal','Diagonal lines']];
  var disabled = inherit ? ' disabled' : '';
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Look and feel</h3>' +
    '<p class="muted" style="margin-top:-6px">What your clients see on the booking page. Pick ONE colour and a scheme model — the page generates the button, the highlight, the tints, the gradient and the texture from it, and every label is contrast-checked before it is saved.</p>' +
    '<div class="bk-form">' +
      '<label style="flex-direction:row;align-items:center;gap:8px"><input type="checkbox" id="bkThInherit" style="width:auto"' + (inherit ? ' checked' : '') + ' onchange="bkThemeInheritToggle()"> Use my account colour and style<span class="muted" style="font-weight:400">Uncheck to give this one calendar its own brand.</span></label>' +
      '<label>Brand colour — the ONE colour<input id="bkThBrand" type="color" value="' + escapeHtml(t.brand || '#6366f1') + '"' + disabled + ' oninput="bkSyncThemeHex()"></label>' +
      '<label>Hex<input id="bkThBrandHex" maxlength="7" placeholder="#6366f1" value="' + escapeHtml(t.brand || '') + '" style="font-family:ui-monospace,monospace"' + disabled + ' oninput="bkSyncThemePicker()"></label>' +
      '<label>Scheme model<select id="bkThScheme"' + disabled + '>' + schemes.map(function (o) {
        return '<option value="' + o[0] + '"' + ((t.scheme || 'monochromatic') === o[0] ? ' selected' : '') + '>' + o[1] + '</option>';
      }).join('') + '</select></label>' +
      '<label>Background texture<select id="bkThPattern"' + disabled + '>' + patterns.map(function (o) {
        return '<option value="' + o[0] + '"' + ((t.pattern || 'none') === o[0] ? ' selected' : '') + '>' + o[1] + '</option>';
      }).join('') + '</select><span class="muted" style="font-weight:400">A subtle, low-contrast texture. Scheme + gradient + texture is the maximum; nothing else stacks.</span></label>' +
      '<label style="flex-direction:row;align-items:center;gap:8px"><input type="checkbox" id="bkThGradient" style="width:auto"' + (t.gradient ? ' checked' : '') + disabled + '> Gradient header and section backgrounds<span class="muted" style="font-weight:400">A light blend of the same scheme, with a sane default stop.</span></label>' +
      '<label>Font<select id="bkThFont">' + fonts.map(function (f) {
        return '<option value="' + f[0] + '"' + ((t.font || 'system') === f[0] ? ' selected' : '') + '>' + f[1] + '</option>';
      }).join('') + '</select></label>' +
      '<label style="flex-direction:row;align-items:center;gap:8px"><input type="checkbox" id="bkThInkOn" style="width:auto"' + (t.ink ? ' checked' : '') + ' onchange="bkThemeAdvancedToggle()"> Override the text colour</label>' +
      '<label>Text colour<input id="bkThInk" type="color" value="' + escapeHtml(t.ink || '#0f172a') + '"' + (t.ink ? '' : ' disabled') + ' oninput="bkSyncInkHex()"></label>' +
      '<label>Text hex<input id="bkThInkHex" maxlength="7" value="' + escapeHtml(t.ink || '#0f172a') + '" style="font-family:ui-monospace,monospace"' + (t.ink ? '' : ' disabled') + ' oninput="bkSyncInkPicker()"></label>' +
      '<label style="flex-direction:row;align-items:center;gap:8px"><input type="checkbox" id="bkThBgOn" style="width:auto"' + (t.bg ? ' checked' : '') + ' onchange="bkThemeAdvancedToggle()"> Override the page background</label>' +
      '<label>Page background<input id="bkThBg" type="color" value="' + escapeHtml(t.bg || '#f8fafc') + '"' + (t.bg ? '' : ' disabled') + ' oninput="bkSyncBgHex()"></label>' +
      '<label>Background hex<input id="bkThBgHex" maxlength="7" value="' + escapeHtml(t.bg || '#f8fafc') + '" style="font-family:ui-monospace,monospace"' + (t.bg ? '' : ' disabled') + ' oninput="bkSyncBgPicker()"></label>' +
      '<label>Logo for this booking page<input type="file" id="bkThLogoFile" accept="image/png,image/jpeg,image/gif,image/webp" onchange="bkUploadLogo(this)"><span class="muted" style="font-weight:400">PNG, JPEG, GIF or WebP. A large image is shrunk for you. It goes on this page, and becomes your account logo everywhere else too.</span></label>' +
      '<label>Or paste a logo address (https)<input id="bkThLogo" placeholder="https://…/logo.png" value="' + escapeHtml(t.logo_url || '') + '" oninput="bkPaintLogoPreview()"><span class="muted" style="font-weight:400">Leave it empty to use your account logo.</span></label>' +
      '<div id="bkThLogoPreview" style="margin:0 0 10px">' + bkLogoPreviewHtml(t.logo_url) + '</div>' +
      '<div class="bk-form"><label>&nbsp;</label><div style="padding-top:6px"><button type="button" class="btn btn-secondary btn-sm" onclick="bkUseWorkspaceLogo()">Use my account logo</button> <button type="button" class="btn btn-ghost btn-sm" onclick="bkClearLogo()">Remove from this page</button></div></div>' +
      '<label>Checkout link for paid items<input id="bkCheckout" placeholder="https://…/pay" value="' + escapeHtml((cal.settings && cal.settings.checkout_url) || '') + '"><span class="muted" style="font-weight:400">When a booking costs money, the buyer is sent here with their reference. Leave empty and the thank-you page says a payment link is coming.</span></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkSaveTheme()">Save look</button>' +
    '<a class="btn btn-secondary" style="margin-left:8px" href="' + bkFullLink(cal.slug) + '" target="_blank" rel="noopener">Preview</a>' +
    '</div>';
}

/* The picker and the hex box are two views of ONE value, and the inheritance checkbox decides
 * whether this calendar carries its own colour at all. */
function bkThemeInheritToggle() {
  var on = !(document.getElementById('bkThInherit') || {}).checked;
  ['bkThBrand', 'bkThBrandHex', 'bkThScheme', 'bkThPattern', 'bkThGradient'].forEach(function (id) {
    var el = document.getElementById(id); if (el) el.disabled = !on;
  });
}
function bkPair(picker, hex, from) {
  var p = document.getElementById(picker), h = document.getElementById(hex);
  if (!p || !h) return;
  if (from === 'picker') h.value = (p.value || '').toLowerCase();
  if (from === 'hex' && /^#[0-9a-fA-F]{6}$/.test(h.value || '')) p.value = h.value.toLowerCase();
}
function bkSyncThemeHex() { bkPair('bkThBrand', 'bkThBrandHex', 'picker'); }
function bkSyncThemePicker() { bkPair('bkThBrand', 'bkThBrandHex', 'hex'); }
function bkSyncInkHex() { bkPair('bkThInk', 'bkThInkHex', 'picker'); }
function bkSyncInkPicker() { bkPair('bkThInk', 'bkThInkHex', 'hex'); }
function bkSyncBgHex() { bkPair('bkThBg', 'bkThBgHex', 'picker'); }
function bkSyncBgPicker() { bkPair('bkThBg', 'bkThBgHex', 'hex'); }
function bkThemeAdvancedToggle() {
  [['bkThInkOn', 'bkThInk', 'bkThInkHex'], ['bkThBgOn', 'bkThBg', 'bkThBgHex']].forEach(function (t) {
    var on = (document.getElementById(t[0]) || {}).checked;
    [t[1], t[2]].forEach(function (id) { var el = document.getElementById(id); if (el) el.disabled = !on; });
  });
}

async function bkSaveTheme() {
  var inherit = (document.getElementById('bkThInherit') || {}).checked;
  var theme = { font: document.getElementById('bkThFont').value };
  // PER-CALENDAR OVERRIDE, FIELD BY FIELD. Inheriting means the keys are absent from the saved theme,
  // so the page falls back to the account's colour and scheme. Unchecking writes this calendar's
  // own ONE colour plus its scheme model and treatments; the server refuses a colour that cannot
  // carry a readable label, and says why.
  if (!inherit) {
    var hex = (document.getElementById('bkThBrandHex').value || '').trim();
    if (!/^#[0-9a-fA-F]{6}$/.test(hex)) {
      bkFlash('A brand colour must be a six-digit hex value such as #157d97.', false);
      return;
    }
    theme.brand = hex.toLowerCase();
    theme.scheme = document.getElementById('bkThScheme').value;
    theme.gradient = !!(document.getElementById('bkThGradient') || {}).checked;
    theme.pattern = document.getElementById('bkThPattern').value;
  }
  if ((document.getElementById('bkThInkOn') || {}).checked) {
    theme.ink = document.getElementById('bkThInk').value;
  }
  if ((document.getElementById('bkThBgOn') || {}).checked) {
    theme.bg = document.getElementById('bkThBg').value;
  }
  // ALWAYS written, including empty (2026-12-05): before this, the field only sent a logo when it
  // was non-empty, so an owner who cleared it stayed stuck with the wrong picture. An empty value is
  // valid server-side and the public page then falls back to the account logo.
  theme.logo_url = (document.getElementById('bkThLogo').value || '').trim();
  try {
    var checkout = (document.getElementById('bkCheckout').value || '').trim();
    await bkCall('PATCH', '/calendars/' + BK.current, {
      settings: { theme: theme, checkout_url: checkout }
    });
    await bkOpenDetail(BK.current, true);
    bkRender();
    bkFlash('Look saved — your booking page uses it now.');
  } catch (e) { bkFlash(e.message, false); }
}

/* A logo the owner can SEE and PICK, instead of a URL they must host somewhere else first
 * (2026-12-05). The panel used to ask for a pasted https address — the only picture surface in this
 * app that did — so an owner whose logo was on their laptop had no way to put it on the booking page,
 * and one whose logo was already uploaded under Branding had to go and find its address. The upload
 * writes the SAME account logo the Branding screen writes (POST /api/account/branding/logo, the
 * only writer of tenants.logo_url), and this page's theme then points at the served copy. */
var BK_LOGO_MAX_BYTES = 2031616;

function bkLogoAbsolute(u) {
  var s = String(u || '').trim();
  if (!s) return '';
  if (/^https:\/\//i.test(s)) return s;
  if (s.charAt(0) === '/') return location.origin + s;
  return '';
}

function bkLogoPreviewHtml(u) {
  var abs = bkLogoAbsolute(u);
  if (!abs) {
    return '<span class="muted" style="font-size:12.5px">No logo of its own — the page shows your account logo, or just your business name if you have none.</span>';
  }
  return '<img src="' + escapeHtml(abs) + '" alt="Logo preview" style="height:44px;width:auto;max-width:220px;object-fit:contain;border-radius:6px;background:#fff;padding:4px;border:1px solid #e2e8f0">';
}

function bkPaintLogoPreview() {
  var box = document.getElementById('bkThLogoPreview');
  var f = document.getElementById('bkThLogo');
  if (box) box.innerHTML = bkLogoPreviewHtml(f ? f.value : '');
}

async function bkUploadLogo(input) {
  if (!input || !input.files || !input.files[0]) return;
  var file = input.files[0];
  var toSend = file;
  if (file.size > BK_LOGO_MAX_BYTES - 65536) {
    bkFlash('Shrinking that image so it fits…');
    try { toSend = await window.csShrinkImage(file, BK_LOGO_MAX_BYTES - 65536, 1600); } catch (_) { toSend = null; }
    if (!toSend || toSend.size > BK_LOGO_MAX_BYTES - 65536) {
      bkFlash('That image could not be shrunk to fit — please choose a smaller one.', false);
      return;
    }
  }
  var fd = new FormData();
  var name = (toSend !== file)
    ? (String(file.name || 'logo').replace(/\.[^.]+$/, '') + '.jpg')
    : (file.name || 'logo');
  fd.append('file', toSend, name);
  try {
    var res = await fetch('/api/account/branding/logo', {
      method: 'POST', headers: { 'Authorization': 'Bearer ' + STATE.token }, body: fd,
    });
    if (!res.ok) {
      var detail = '';
      try { var j = await res.json(); detail = (j && (j.message || j.error)) || ''; } catch (_) {}
      throw new Error(detail || ('HTTP ' + res.status));
    }
    var d = await res.json();
    var abs = bkLogoAbsolute(d && d.logo_url);
    var field = document.getElementById('bkThLogo');
    if (field) field.value = abs;
    bkPaintLogoPreview();
    await bkSaveTheme();
    bkFlash('Logo uploaded and saved — your booking page uses it now.');
  } catch (e) {
    bkFlash('Could not upload that image: ' + e.message, false);
  } finally {
    input.value = '';
  }
}

async function bkUseWorkspaceLogo() {
  try {
    var d = await API.get('/account/branding');
    var abs = bkLogoAbsolute(d && d.logo_url);
    if (!abs) {
      bkFlash('Your account has no logo yet — upload one here, or add it under Branding.', false);
      return;
    }
    var field = document.getElementById('bkThLogo');
    if (field) field.value = abs;
    bkPaintLogoPreview();
    await bkSaveTheme();
    bkFlash('Saved — this page uses your account logo.');
  } catch (e) { bkFlash('Could not read your account logo: ' + e.message, false); }
}

function bkClearLogo() {
  var field = document.getElementById('bkThLogo');
  if (field) field.value = '';
  bkPaintLogoPreview();
  bkSaveTheme();
}

/* Who hears about a booking, when to remind them, and what tag the contact gets. Three lists saved
 * together (PUT), because they are one decision and a partial save is how half-configured calendars
 * happen. */
function bkNotifyPanel() { return '<div id="bkNotifyCard"></div>'; }

async function bkLoadNotify() {
  var card = document.getElementById('bkNotifyCard');
  if (!card || !BK.current) return;
  try {
    var n = await bkCall('GET', '/calendars/' + BK.current + '/notifications');
    BK.notify = n || { notify_emails: [], reminders: [], tag_rules: [], list_rules: [] };
  // The list picker needs the account's own lists. Loaded once, silently: a failure here must not stop
  // the rest of the panel rendering, it leaves the picker empty with its own explanation.
  if (!BK.lists) {
    try {
      var lr = await API.get('/lists');
      BK.lists = (lr && (lr.lists || lr)) || [];
    } catch (e) { BK.lists = []; }
  }
    bkRenderNotify();
  } catch (e) {
    card.innerHTML = '<div class="card"><p class="muted">Could not load notification settings — ' + escapeHtml(e.message) + '</p></div>';
  }
}

function bkRenderNotify() {
  var card = document.getElementById('bkNotifyCard');
  if (!card) return;
  var n = BK.notify || { notify_emails: [], reminders: [], tag_rules: [], list_rules: [] };
  // A SAVED RULE IS A ROW YOU CAN SEE, CORRECT AND REMOVE (ZaarHub, 2026-11-23). A rule that saved
  // but could not be read back, changed or deleted is a rule nobody can trust: the counter said
  // "1 rule" while the screen showed only a blank form, so the only way to check it was by looking in
  // the database.
  function rowList(items, render, removeFn, editFn) {
    return items.length
      ? '<div style="margin:6px 0 10px">' + items.map(function (it, i) {
          return '<div class="line" style="display:flex;justify-content:space-between;align-items:center;padding:6px 10px;border:1px solid #e2e8f0;border-radius:8px;margin-bottom:6px">' +
            '<span style="font-size:13px">' + render(it) + '</span>' +
            '<span style="white-space:nowrap">' +
            (editFn ? '<button class="btn btn-secondary btn-sm" onclick="' + editFn + '(' + i + ')">Edit</button> ' : '') +
            '<button class="btn btn-secondary btn-sm" onclick="' + removeFn + '(' + i + ')">Remove</button></span></div>';
        }).join('') + '</div>'
      : '<p class="muted" style="margin:4px 0 10px;font-size:12.5px">None yet.</p>';
  }
  card.innerHTML = '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Who hears about a booking</h3>' +
    '<p class="muted" style="margin-top:-6px">The client always gets a confirmation. Add the people who should know too, and choose when to remind.</p>' +

    '<strong style="font-size:13px">Team members</strong>' +
    rowList(n.notify_emails, function (e) { return escapeHtml(e.email) + (e.label ? ' <span class="muted">· ' + escapeHtml(e.label) + '</span>' : ''); }, 'bkRemoveEmail') +
    '<div class="bk-form"><label>Add an address<input id="bkNewEmail" placeholder="team@yourcompany.com"></label>' +
    '<label>Label (optional)<input id="bkNewEmailLabel" placeholder="Bookings"></label></div>' +
    '<button class="btn btn-secondary btn-sm" onclick="bkAddEmail()">Add address</button>' +

    '<hr style="border:none;border-top:1px dashed #e2e8f0;margin:16px 0">' +
    '<strong style="font-size:13px">Reminders</strong>' +
    rowList(n.reminders, function (r) {
      return bkOffsetWords(r.offset_minutes) + ' — to the ' + escapeHtml(r.audience);
    }, 'bkRemoveReminder') +
    '<div class="bk-form">' +
      '<label>When<select id="bkNewOffset">' +
        '<option value="60">1 hour before</option><option value="180">3 hours before</option>' +
        '<option value="1440" selected>1 day before</option><option value="2880">2 days before</option>' +
        '<option value="10080">1 week before</option></select></label>' +
      '<label>Who<select id="bkNewAudience"><option value="customer">The client</option><option value="team">The team</option></select></label>' +
    '</div>' +
    '<button class="btn btn-secondary btn-sm" onclick="bkAddReminder()">Add reminder</button>' +

    '<hr style="border:none;border-top:1px dashed #e2e8f0;margin:16px 0">' +
    '<strong style="font-size:13px">Tags on the contact</strong>' +
    rowList(n.tag_rules, function (t) {
      return 'Tag <b>' + escapeHtml(t.tag_name) + '</b> <span class="muted">· on ' + escapeHtml(t.stage) + ' · ' + escapeHtml(t.mode) + '</span>';
    }, 'bkRemoveTagRule', 'bkEditTagRule') +
    '<div class="bk-form">' +
      '<label>Tag name<input id="bkNewTag" placeholder="Consultation Booked"></label>' +
      '<label>When<select id="bkNewStage"><option value="confirm">On confirm</option><option value="cancel">On cancel</option></select></label>' +
      '<label>Do<select id="bkNewMode"><option value="add">Add it</option><option value="remove">Remove it</option></select></label>' +
    '</div>' +
    '<button class="btn btn-secondary btn-sm" onclick="bkAddTagRule()">Add tag rule</button>' +
    '<div class="muted" id="bkRuleNoteTag" style="font-size:12.5px;margin-top:6px"></div>' +
    '<p class="muted" style="font-size:12px;margin:10px 0 0">Tags are matched ignoring case, so “Webinar” and “webinar” stay one tag.</p>' +
    '<hr style="border:none;border-top:1px dashed #e2e8f0;margin:16px 0">' +
    '<strong style="font-size:13px">Lists on the contact</strong>' +
    '<p class="muted" style="font-size:12px;margin:2px 0 8px">A booking can put the person in a list as well as tag them — either one can be what an automation watches.</p>' +
    rowList(n.list_rules, function (l) {
      return 'List <b>' + escapeHtml(l.list_name || l.list_id) + '</b> <span class="muted">· on ' + escapeHtml(l.stage) + ' · ' +
        (l.mode === 'remove' ? 'take out' : 'add') + '</span>';
    }, 'bkRemoveListRule', 'bkEditListRule') +
    '<div class="bk-form">' +
    // NO SILENT FIRST OPTION (the bug that made a Palm Bay calendar appear to save an Apopka list):
    // the dropdown starts empty, so submitting without choosing cannot store whichever list happens to
    // sort first. The account's own city is suggested first to make the right choice the easy one.
    '<label>List<select id="bkNewList">' +
      '<option value="">Choose a list…</option>' +
      (BK.lists || []).slice().sort(function (a, b) {
        var cal = ((BK.detail && BK.detail.calendar && BK.detail.calendar.name) || '').toLowerCase();
        var hit = function (l) {
          var first = (l.name || '').split(' - ')[0].toLowerCase();
          return cal.indexOf(first) >= 0 ? 0 : 1;
        };
        return hit(a) - hit(b) || (a.name || '').localeCompare(b.name || '');
      }).map(function (l) {
        return '<option value="' + escapeHtml(l.id) + '">' + escapeHtml(l.name) + '</option>';
      }).join('') + '</select></label>' +
    '<label>When<select id="bkNewListStage"><option value="confirm">On confirm</option><option value="cancel">On cancel</option></select></label>' +
    '<label>Do<select id="bkNewListMode"><option value="add">Add to list</option><option value="remove">Take out of list</option></select></label>' +
    '</div>' +
    '<button class="btn btn-secondary btn-sm" onclick="bkAddListRule()">Add list rule</button>' +
    '<div class="muted" id="bkRuleNoteList" style="font-size:12.5px;margin-top:6px"></div>' +
    ((BK.lists && BK.lists.length) ? '' :
      '<p class="muted" style="font-size:12px;margin:10px 0 0">No lists yet — create one under Contacts → Lists and it appears here.</p>') +
    '</div>';
}

function bkOffsetWords(mins) {
  if (mins % 10080 === 0) return (mins / 10080) + (mins === 10080 ? ' week' : ' weeks');
  if (mins % 1440 === 0) return (mins / 1440) + (mins === 1440 ? ' day' : ' days');
  if (mins % 60 === 0) return (mins / 60) + (mins === 60 ? ' hour' : ' hours');
  return mins + ' minutes';
}

function bkAddEmail() {
  var v = (document.getElementById('bkNewEmail').value || '').trim();
  if (!v) return;
  BK.notify.notify_emails.push({ email: v, label: (document.getElementById('bkNewEmailLabel').value || '').trim() });
  bkSaveNotify();
}
function bkAddReminder() {
  BK.notify.reminders.push({
    offset_minutes: parseInt(document.getElementById('bkNewOffset').value, 10),
    audience: document.getElementById('bkNewAudience').value
  });
  bkSaveNotify();
}
function bkAddTagRule() {
  var name = (document.getElementById('bkNewTag').value || '').trim();
  if (!name) { bkFlash('Give the tag a name.', false); return; }
  var tagRule = {
    tag_name: name,
    stage: document.getElementById('bkNewStage').value,
    mode: document.getElementById('bkNewMode').value
  };
  BK.notify.tag_rules = BK.notify.tag_rules || [];
  if (BK.editingTag != null && BK.notify.tag_rules[BK.editingTag]) {
    BK.notify.tag_rules[BK.editingTag] = tagRule;
    BK.editingTag = null;
    var tnote = document.getElementById('bkRuleNoteTag');
    if (tnote) tnote.innerHTML = '';
  } else {
    BK.notify.tag_rules.push(tagRule);
  }
  bkSaveNotify();
}

function bkAddListRule() {
  var sel = document.getElementById('bkNewList');
  var listId = sel ? sel.value : '';
  if (!listId) { bkFlash('Choose the list this booking should go into — the dropdown does not pick one for you.', false); return; }
  BK.notify.list_rules = BK.notify.list_rules || [];
  var rule = {
    list_id: listId,
    stage: document.getElementById('bkNewListStage').value,
    mode: document.getElementById('bkNewListMode').value
  };
  if (BK.editingList != null && BK.notify.list_rules[BK.editingList]) {
    // REPLACE, never append: an edit that added a second rule would leave the wrong one still firing.
    BK.notify.list_rules[BK.editingList] = rule;
    BK.editingList = null;
    var note = document.getElementById('bkRuleNoteList');
    if (note) note.innerHTML = '';
  } else {
    BK.notify.list_rules.push(rule);
  }
  bkSaveNotify();
}

async function bkSaveNotify() {
  try {
    BK.notify = await bkCall('PUT', '/calendars/' + BK.current + '/notifications', BK.notify);
    bkRenderNotify();
    bkFlash('Saved.');
  } catch (e) { bkFlash(e.message, false); }
}

/* What the booking ADDRESS does at its root. Per account, because the address belongs to the
 * business, not to one calendar: send visitors anywhere (including another calendar), or let
 * CoreSwift list what this business can book. */
/* AN ADDRESS PER WORKSPACE (David, 2026-11-23): "each account might have multiple calendars so
 * they need to be able to have their sub domain". An account selling one newsletter per town gets one
 * public address per newsletter, and each address lists only that account's calendars. Nothing is
 * provisioned outside the app for a new address: the wildcard already answers any
 * <label>.coreswiftcrm.com over https, so an address works the moment it is saved. */
/* CHECK EVERY CALENDAR IN ONE READ (ZaarHub, 2026-11-23). Verifying ten calendars by clicking through
 * ten forms is what made a correct rule look like a broken one. One call answers with every calendar's
 * account, address, positions, tag rule and list rule — and names what looks wrong. */
function bkSummaryPanel() {
  var d = BK.summary;
  if (!d) return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Check every calendar</h3>' +
    '<p class="muted" style="margin-top:-6px">One read of every calendar here: account, address, positions, tag rule and list rule — and anything that looks wrong.</p>' +
    '<button class="btn btn-secondary" onclick="bkLoadSummary()">Check every calendar</button></div>';
  var lines = (d.lines || []).map(function (l) { return '<li>' + escapeHtml(l) + '</li>'; }).join('');
  var problems = (d.problems || []);
  var phtml = problems.length
    ? '<ul style="margin:8px 0 0;padding-left:18px">' + problems.map(function (x) {
        return '<li style="color:#b45309;margin-bottom:4px">' + escapeHtml(x) + '</li>'; }).join('') + '</ul>'
    : '<p style="color:#059669;margin:8px 0 0">No problems found across ' + (d.count || 0) + ' calendar' + ((d.count === 1) ? '' : 's') + '.</p>';
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Check every calendar</h3>' +
    '<p class="muted" style="margin-top:-6px">' + (d.count || 0) + ' calendar' + ((d.count === 1) ? '' : 's') + ' on this account.</p>' +
    '<ul style="margin:6px 0 0;padding-left:18px">' + lines + '</ul>' +
    '<h4 style="margin:14px 0 0">Worth a look</h4>' + phtml +
    '<button class="btn btn-secondary btn-sm" style="margin-top:10px" onclick="bkLoadSummary()">Check again</button>' +
    '</div>';
}

async function bkLoadSummary() {
  try { BK.summary = await API.get('/booking/calendars/summary'); }
  catch (e) { bkFlash(e.message, false); return; }
  bkRender();
}

function bkWorkspaceHostsPanel() {
  var d = BK.wsHosts;
  if (!d || !d.workspaces || !d.workspaces.length) return '';
  var rows = d.workspaces.map(function (w) {
    var inputId = 'bkws_' + w.id;
    return '<tr>' +
      '<td><strong>' + escapeHtml(w.name) + '</strong>' +
        (w.is_default ? ' <span class="badge">default</span>' : '') +
        '<div class="muted" style="font-size:12px">' + w.calendars + ' calendar' + (w.calendars === 1 ? '' : 's') + '</div></td>' +
      '<td><div style="display:flex;gap:8px;align-items:center">' +
        '<input id="' + inputId + '" value="' + escapeHtml(w.subdomain || '') + '" placeholder="palm-bay-pulse" style="min-width:180px">' +
        '<span class="muted">.' + escapeHtml(d.system_domain) + '</span>' +
        '<button class="btn btn-secondary btn-sm" onclick="bkSaveWsHost(\'' + w.id + '\')">Save</button>' +
      '</div></td>' +
      '<td>' + (w.url
        ? '<a href="' + escapeHtml(w.url) + '" target="_blank" rel="noopener">' + escapeHtml(w.url.replace('https://', '')) + '</a>'
        : '<span class="muted">no address yet</span>') + '</td>' +
      '<td><div style="display:flex;gap:8px;align-items:center">' +
        '<input id="bkdom_' + w.id + '" value="' + escapeHtml(w.custom_domain || '') + '" placeholder="yourbusiness.com" style="min-width:170px">' +
        '<button class="btn btn-secondary btn-sm" onclick="bkSaveWsDomain(\'' + w.id + '\')">Save</button>' +
        '<button class="btn btn-secondary btn-sm" onclick="bkShowDns(\'' + w.id + '\')">DNS</button>' +
      '</div>' +
      (w.custom_domain_status && w.custom_domain_status !== 'verified'
        ? '<div class="muted" style="font-size:12px;margin-top:2px">' + escapeHtml(w.custom_domain_status) + '</div>' : '') +
      '</td>' +
    '</tr>';
  }).join('');
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Address per account</h3>' +
    '<p class="muted" style="margin-top:-6px">Each account can have its own public address, and it lists only that account&rsquo;s calendars. Letters, numbers and hyphens — it becomes <em>your-name.' + escapeHtml(d.system_domain) + '</em>.</p>' +
    '<table class="table"><thead><tr><th>Account</th><th>Address on our domain</th><th>Live link</th><th>Your own domain</th></tr></thead><tbody>' + rows + '</tbody></table>' +
    '<div id="bkDnsPanel"></div>' +
    '<span class="bk-flash" id="bkwsFlash"></span>' +
    '</div>';
}

async function bkLoadWsHosts() {
  // NOT bkCall: that helper prefixes `/booking`. These routes live at /api/calendar-host, next to the
  // account-level address this screen already reads.
  try { BK.wsHosts = await API.get('/calendar-host/workspaces'); } catch (e) { BK.wsHosts = null; }
}

function bkWsFlash(msg, ok) {
  var el = document.getElementById('bkwsFlash');
  if (!el) { bkFlash(msg, ok); return; }
  el.textContent = msg;
  el.className = 'bk-flash ' + (ok === false ? 'bad' : 'good');
  setTimeout(function () { el.textContent = ''; }, 7000);
}

/* WHERE THE DNS RECORDS COME FROM (David, 2026-11-23): "have instructions where users can get the DNS
 * information to put in Cloudflare". Pressing DNS on an account asks the server for the exact records
 * and a live verdict on them, and prints both here — the table to copy and the sentence saying what is
 * still missing. The records are computed from the account's platform address, so they cannot drift
 * from what this app actually answers on. */
async function bkShowDns(id) {
  var box = document.getElementById('bkDnsPanel');
  if (!box) return;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Reading DNS…</div>';
  var d;
  try { d = await API.get('/calendar-host/workspaces/' + id + '/dns'); }
  catch (e) { box.innerHTML = '<p class="muted" style="padding:8px 0">' + escapeHtml(e.message) + '</p>'; return; }
  var recs = (d.records || []).map(function (r) {
    return '<tr><td><code>' + escapeHtml(r.type) + '</code></td><td><code>' + escapeHtml(r.name) + '</code></td>' +
      '<td><code>' + escapeHtml(r.value) + '</code></td><td>' + escapeHtml(r.ttl) + '</td>' +
      '<td>' + (r.proxied ? 'Proxied (orange cloud)' : 'DNS only') + '</td>' +
      '<td class="muted" style="font-size:12px">' + escapeHtml(r.why || '') + '</td></tr>';
  }).join('');
  var c = d.check || {};
  var verdictColor = c.answered_by_app ? '#059669' : '#b45309';
  box.innerHTML = '<div style="border-top:1px solid rgba(128,128,128,.25);padding-top:12px;margin-top:6px">' +
    '<h4 style="margin:6px 0">DNS for ' + escapeHtml(d.workspace) + '</h4>' +
    '<p class="muted" style="margin-top:0">Add the first record at your DNS provider — Cloudflare → your domain → DNS → Records → Add record. Leave <strong>Proxied</strong> on. ' +
      'Then Cloudflare → SSL/TLS → Overview → <strong>Flexible</strong>.</p>' +
    '<table class="table"><thead><tr><th>Type</th><th>Name</th><th>Target</th><th>TTL</th><th>Proxy</th><th>Why</th></tr></thead><tbody>' + recs + '</tbody></table>' +
    '<p style="color:' + verdictColor + '"><strong>Check:</strong> ' + escapeHtml(c.verdict || '') + '</p>' +
    '<p class="muted" style="font-size:12px">Platform address: <code>' + escapeHtml(d.platform_host) + '</code>' +
      (d.custom_domain ? ' · your domain: <code>' + escapeHtml(d.custom_domain) + '</code> (' + escapeHtml(d.custom_domain_status || 'pending') + ')' : '') + '</p>' +
    '</div>';
}

async function bkSaveWsDomain(id) {
  var input = document.getElementById('bkdom_' + id);
  var value = input ? (input.value || '').trim() : '';
  if (!value) { bkWsFlash('Type the domain that should point here.', false); return; }
  try {
    var r = await API.patch('/calendar-host/workspaces/' + id, { custom_domain: value });
    await bkLoadWsHosts();
    bkRender();
    bkWsFlash(r.custom_domain ? ('Saved — ' + r.custom_domain + ' is waiting for its DNS record.') : 'Saved.', true);
    await bkShowDns(id);
  } catch (e) { bkWsFlash(e.message, false); }
}

async function bkSaveWsHost(id) {
  var input = document.getElementById('bkws_' + id);
  var value = input ? (input.value || '').trim() : '';
  if (!value) { bkWsFlash('Type the address this account should answer on.', false); return; }
  try {
    var r = await API.patch('/calendar-host/workspaces/' + id, { subdomain: value });
    await bkLoadWsHosts();
    bkRender();
    bkWsFlash(r.message || 'Saved.', true);
  } catch (e) { bkWsFlash(e.message, false); }
}

function bkHostPanel() {
  var h = BK.host || {};
  return bkWorkspaceHostsPanel() + bkSummaryPanel() +
    '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Your booking address</h3>' +
    '<p class="muted" style="margin-top:-6px">What happens when someone opens your booking address with no calendar chosen. Leave the redirect empty and visitors see the calendars below.</p>' +
    '<div class="bk-form">' +
      '<label>Redirect to (optional)<input id="bkHostUrl" placeholder="https://your-site.com/book" value="' + escapeHtml(h.root_redirect_url || '') + '">' +
      '<span class="muted" style="font-weight:400">https://, http:// or a path. Use {calendar} to send them to your default calendar instead of a fixed address.</span></label>' +
      '<label>Default calendar<select id="bkHostDefault"><option value="">— none —</option>' +
        (BK.list || []).map(function (c) {
          return '<option value="' + escapeHtml(c.slug) + '"' + ((h.default_calendar_slug === c.slug) ? ' selected' : '') + '>' + escapeHtml(c.name) + '</option>';
        }).join('') +
      '</select></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkSaveHost()">Save</button>' +
    '</div>';
}

async function bkLoadHost() {
  try { BK.host = await bkCall('GET', '/host'); } catch (e) { BK.host = {}; }
  await bkLoadWsHosts();
}

async function bkSaveHost() {
  var body = {
    root_redirect_url: (document.getElementById('bkHostUrl').value || '').trim(),
    default_calendar_slug: document.getElementById('bkHostDefault').value
  };
  try {
    BK.host = await bkCall('PUT', '/host', body);
    bkFlash('Saved — your booking address follows this now.');
  } catch (e) { bkFlash(e.message, false); }
}

/* The operator filling a position by hand: the phone call, the invoice, the sponsor who pays by
 * transfer and never opens the page. It goes through the SAME writer as a customer's booking, so a
 * manually filled slot is indistinguishable from one sold on the page — the buyer sees it as taken. */
function bkManualPanel(res) {
  if (!res.length) return '';
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">Fill a position by hand</h3>' +
    '<p class="muted" style="margin-top:-6px">For a booking taken on the phone or by invoice. It blocks the slot for buyers exactly as a sale does.</p>' +
    '<div class="bk-form">' +
      '<label>What<select id="bkManRes" onchange="bkLoadOpenSlots()">' + res.map(function (r) {
        return '<option value="' + r.id + '">' + escapeHtml(r.name) + '</option>';
      }).join('') + '</select></label>' +
      '<label>Open positions<select id="bkManSlot"><option value="">Loading…</option></select></label>' +
      '<label>Business<input id="bkManName" placeholder="Their company"></label>' +
      '<label>Email<input id="bkManEmail" type="email" placeholder="them@company.com"></label>' +
      '<label>Note<input id="bkManNote" placeholder="How they paid, who took the call"></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkManualBook()">Book it and block the slot</button>' +
    '</div>';
}

async function bkLoadOpenSlots() {
  var sel = document.getElementById('bkManSlot');
  if (!sel || !BK.current) return;
  sel.innerHTML = '<option value="">Loading…</option>';
  var resId = document.getElementById('bkManRes').value;
  var today = new Date().toISOString().slice(0, 10);
  // The API refuses a window wider than 92 days (src/booking/service.rs MAX_RANGE_DAYS). Asking for
  // 120 made this dropdown answer 422 and paint "Could not load positions", so a booking by hand was
  // impossible. 90 stays inside the cap. (Measured live: 92 -> 200, 93 -> 422 "range must be 0-92 days".)
  var later = new Date(Date.now() + 90 * 864e5).toISOString().slice(0, 10);
  try {
    var rows = await bkCall('GET', '/calendars/' + BK.current + '/availability?from=' + today + '&to=' + later);
    var open = (rows || []).filter(function (a) { return a.resource_id === resId && a.remaining > 0; });
    if (!open.length) { sel.innerHTML = '<option value="">Nothing open right now</option>'; return; }
    sel.innerHTML = open.map(function (a) {
      var key = a.slot_id || a.starts_at;
      return '<option value="' + escapeHtml(key) + '" data-slot="' + (a.slot_id || '') + '" data-start="' + (a.starts_at || '') + '">' +
        escapeHtml(new Date(a.starts_at).toLocaleString()) + '</option>';
    }).join('');
  } catch (e) {
    sel.innerHTML = '<option value="">Could not load positions</option>';
  }
}

async function bkManualBook() {
  var sel = document.getElementById('bkManSlot');
  var opt = sel.options[sel.selectedIndex];
  if (!opt || !opt.value) { bkFlash('Pick an open position first.', false); return; }
  var body = {
    resource_id: document.getElementById('bkManRes').value,
    customer_name: (document.getElementById('bkManName').value || '').trim(),
    customer_email: (document.getElementById('bkManEmail').value || '').trim(),
    notes: (document.getElementById('bkManNote').value || '').trim(),
    confirm: true
  };
  if (opt.getAttribute('data-slot')) body.slot_id = opt.getAttribute('data-slot');
  else body.starts_at = opt.getAttribute('data-start');
  try {
    await bkCall('POST', '/calendars/' + BK.current + '/bookings', body);
    bkFlash('Booked — the position is now blocked for buyers.');
    await bkOpenDetail(BK.current, true);
    bkRender();
    await bkLoadOpenSlots();
    await bkLoadOrders();
  } catch (e) { bkFlash(e.message, false); }
}

/* How much choice a buyer is shown: the three optional caps the owner sets. Enforced by the server,
 * not the page, so the API itself never hands out more than the owner allows. */
function bkRulesPanel(cal) {
  var l = (cal.settings && cal.settings.limits) || {};
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">What buyers are shown</h3>' +
    // THE WINDOW, NOT A CURTAIN (ZaarHub, 2026-11-23). These three numbers decide what a buyer is
    // shown; the sentence underneath is computed from live inventory by the same builder the public
    // page uses, so the console can never describe a limit the page is not applying.
    '<p class="muted" style="margin-top:-6px">These three numbers decide what a buyer is shown. Every open date beyond them still exists — it comes into view as the calendar advances, and as earlier dates are booked.</p>' +
    '<div class="bk-form">' +
      '<label>Options in total<input id="bkLimTotal" type="number" min="1" placeholder="e.g. 5" value="' + escapeHtml(l.max_options || '') + '"></label>' +
      // ONE PER POSITION, not one per calendar: four positions in the same issue are four products.
      '<label>Options per day, per position<input id="bkLimDay" type="number" min="1" placeholder="e.g. 1" value="' + escapeHtml(l.max_per_day || '') + '"><span class="muted" style="font-weight:400">One of EACH thing you sell per date — four positions can still show four tiles on the same day.</span></label>' +
      // ONE SLOT PER BOOKING (David, 2026-12-28: "I shouldn't have the ability to book more than one slot").
      '<label>Slots per booking<input id="bkLimOrder" type="number" min="1" placeholder="e.g. 1" value="' + escapeHtml(l.max_per_order || '') + '"><span class="muted" style="font-weight:400">1 = a visitor can book one time per booking.</span></label>' +
      '<label>How far ahead (days)<input id="bkLimAhead" type="number" min="1" placeholder="e.g. 60" value="' + escapeHtml(l.max_advance_days || '') + '"></label>' +
      // CARD 19: "Don't open before" — earlier days are not offered at all, judged in the calendar's zone.
      '<label>Don\'t open before (optional)<input id="bkLimOpens" type="date" value="' + escapeHtml(l.not_before || '') + '"></label>' +
      // CARD 19: "Look busy" — hides some OPEN times. It never claims a time is taken, and the same
      // times hide on every load; you still see and book everything yourself.
      '<label>Look busy<select id="bkLimBusy">' +
        [['0', 'Show every open time'], ['25', 'Hide a few'], ['50', 'Hide about half'], ['75', 'Show only a few']]
          .map(function (o) { return '<option value="' + o[0] + '"' + ((String(l.look_busy || 0) === o[0]) ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
      '</select><span class="muted" style="font-weight:400">Hidden times stay open for you to book. The page never says a time is taken, and never shows a count.</span></label>' +
      // CARD 18/19: who sees the price is the owner's decision, enforced on the public payload.
      '<label>Price on the booking page<select id="bkPriceMode">' +
        [['shown', 'Shown on the page'], ['private', 'Sent privately after booking'], ['hidden', 'Never shown']]
          .map(function (o) { return '<option value="' + o[0] + '"' + (((cal.settings && cal.settings.price_display) || 'shown') === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
      '</select><span class="muted" style="font-weight:400">Applies to the booking page, its embeds and the quote.</span></label>' +
      // CARD 19: the websites allowed to show this calendar. One per line. Empty = any website.
      '<label>Websites allowed to show this calendar (optional)<textarea id="bkEmbedDomains" rows="2" placeholder="one per line, e.g. xridedrivers.com">' + escapeHtml(((cal.settings && cal.settings.embed_domains) || []).join('\n')) + '</textarea><span class="muted" style="font-weight:400">One address per line. Empty allows any website. Your own page and a direct link always work.</span></label>' +
      // CARD 19 — CONNECTED CALENDARS (David, 2026-12-29). A solopreneur with one calendar per service
      // can connect them so a booking on one blocks the time on the others — by TIME OVERLAP, so a
      // 30-minute booking at 10:00 also blocks a 45-minute opening that starts at 10:00 or 10:15. A
      // calendar left unconnected is untouched and can be sold alongside.
      (function () {
        var others = (BK.list || []).filter(function (c) { return c.id !== cal.id && c.tenant_id === cal.tenant_id; });
        if (!others.length) return '';
        var on = ((cal.settings && cal.settings.connected_calendars) || []);
        return '<div style="grid-column:1/-1;border-top:1px dashed #e2e8f0;padding-top:14px;margin-top:8px">' +
          '<strong>Connected calendars</strong>' +
          '<span class="muted" style="display:block;font-weight:400;margin:4px 0 8px">Tick the other calendars this one shares time with. A booking on any ticked calendar blocks the same minutes here (and the other way round), even when the lengths differ — 30 minutes against 45 minutes still clashes. Leave them all unticked to sell this calendar alongside the others without any clash check.</span>' +
          '<div class="bk-form">' + others.map(function (c) {
            var id = esc(c.id);
            return '<label style="display:flex;align-items:center;gap:8px;font-weight:400">' +
              '<input type="checkbox" class="bkConnCal" value="' + id + '"' + (on.indexOf(c.id) >= 0 ? ' checked' : '') + '> ' +
              esc(c.name || c.slug || c.id) + '</label>';
          }).join('') + '</div>' +
        '</div>';
      })() +
      // CARD 19 REMAINDER (kanban t_506b5608): blocked dates, the reschedule/cancel cutoff, and the
      // two type-specific numbers a multi-day project and a service-call calendar need.
      '<div style="grid-column:1/-1;border-top:1px dashed #e2e8f0;padding-top:14px;margin-top:8px">' +
        '<strong>Days off, and how late a customer can change a booking</strong>' +
        '<div class="bk-form" style="margin-top:10px">' +
          '<label>Blocked dates (optional)<textarea id="bkBlockedDates" rows="2" placeholder="one per line, e.g. 2027-01-05">' + escapeHtml(((cal.settings && cal.settings.blocked_dates) || []).join('\n')) + '</textarea><span class="muted" style="font-weight:400">One day per line, written as YYYY-MM-DD. Nothing is offered on a blocked day and a booking for it is refused by the server.</span></label>' +
          '<label>Cancel cutoff (hours before)<input id="bkCancelCut" type="number" min="0" max="8760" placeholder="e.g. 24" value="' + escapeHtml((cal.settings && cal.settings.cutoff && cal.settings.cutoff.cancel_hours) || '') + '"><span class="muted" style="font-weight:400">A customer can cancel from their own link until this many hours before the booking starts. Empty or 0 = any time.</span></label>' +
          '<label>Reschedule cutoff (hours before)<input id="bkReschedCut" type="number" min="0" max="8760" placeholder="e.g. 24" value="' + escapeHtml((cal.settings && cal.settings.cutoff && cal.settings.cutoff.reschedule_hours) || '') + '"><span class="muted" style="font-weight:400">Same, for moving the booking to another time.</span></label>' +
          (cal.kind === 'multi_day' ? '<label>How many open days the project lasts<input id="bkProjectDays" type="number" min="1" max="90" value="' + escapeHtml((cal.settings && cal.settings.project && cal.settings.project.days) || 3) + '"><span class="muted" style="font-weight:400">Closed days are skipped — a three-day job starting Friday continues Monday when weekends are closed.</span></label>' : '') +
          (cal.kind === 'service_call' ? '<label>Skill the crew must have (optional)<input id="bkServiceSkills" type="text" placeholder="e.g. plumbing" value="' + escapeHtml((((cal.settings && cal.settings.service_call && cal.settings.service_call.required_skills) || []).join(', '))) + '"><span class="muted" style="font-weight:400">Comma separated. Tick a crew member\'s own skills on their position (for example plumbing). Empty = any crew.</span></label>' +
            '<label>Travel time between jobs (minutes)<input id="bkServiceTravel" type="number" min="0" max="240" value="' + escapeHtml((cal.settings && cal.settings.service_call && cal.settings.service_call.travel_min) || 0) + '"><span class="muted" style="font-weight:400">A time is offered only when a crew is free including this much travel; two jobs that clash are refused, naming the job in the way.</span></label>' : '') +
        '</div>' +
      '</div>' +
      // CARD 19 — PICKUPS AND DELIVERIES. Turned on here, the public page asks for a pickup ZIP and
      // a drop-off ZIP before a time is taken, and the SERVER refuses one it does not serve
      // (settings.pickup, enforced in booking/service.rs). Off by default, so every other calendar
      // is untouched.
      '<div style="grid-column:1/-1;border-top:1px dashed #e2e8f0;padding-top:14px;margin-top:8px">' +
        '<strong>Pickups and deliveries</strong>' +
        '<div class="bk-form" style="margin-top:10px">' +
          '<label>Does this calendar ask for pickup and drop-off ZIP codes?<select id="bkPickupOn">' +
            [['', 'No — ordinary bookings'], ['1', 'Yes — ask for both ZIP codes']]
              .map(function (o) { return '<option value="' + o[0] + '"' + (((cal.settings && cal.settings.pickup && cal.settings.pickup.enabled) ? '1' : '') === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
          '</select><span class="muted" style="font-weight:400">A pickup calendar asks where to collect and where to drop off before a time is offered.</span></label>' +
          '<label>ZIP codes you collect and deliver in (optional)<textarea id="bkPickupZips" rows="2" placeholder="one per line, e.g. 32901">' + escapeHtml((((cal.settings && cal.settings.pickup && cal.settings.pickup.area_zips) || []).join('\n'))) + '</textarea><span class="muted" style="font-weight:400">One 5-digit ZIP per line. Empty serves everywhere. A ZIP outside this list is refused when someone tries to book.</span></label>' +
        '</div>' +
      '</div>' +
      // CARD 19 — WHAT A SPONSOR IS ASKED FOR AFTER PAYING. A placement (ad slot) calendar sends the
      // instruction email itself; the wording, the address ads go to and the day the ad is due are
      // this account's own choices. "Email or upload form" is the default; "Email only" never shows a
      // form link, and "Upload form only" carries no reply instructions.
      (cal.kind === 'inventory' ? (function () {
        var ad = (cal.settings && cal.settings.ad_mail) || {};
        var mode = ad.mode || 'both';
        return '<div style="grid-column:1/-1;border-top:1px dashed #e2e8f0;padding-top:14px;margin-top:8px">' +
          '<strong>After a sponsor pays: how they send their ad</strong>' +
          '<div class="bk-form" style="margin-top:10px">' +
            '<label>Sponsors can use<select id="bkAdMode">' +
              [['both', 'Email or upload form'], ['email', 'Email only'], ['form', 'Upload form only']]
                .map(function (o) { return '<option value="' + o[0] + '"' + (mode === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
            '</select><span class="muted" style="font-weight:400">The instruction email changes to match this choice.</span></label>' +
            '<label>Send ads to<input id="bkAdTo" type="email" placeholder="ads@yourbusiness.com" value="' + escapeHtml(ad.to || '') + '"></label>' +
            '<label>Ad is due<select id="bkAdDue">' +
              [['1', '1 day before'], ['2', '2 days before'], ['3', '3 days before'], ['5', '5 days before']]
                .map(function (o) { return '<option value="' + o[0] + '"' + (String(ad.due_days || 2) === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
            '</select></label>' +
            '<label style="grid-column:1/-1">Email subject<input id="bkAdSubject" type="text" value="' + escapeHtml(ad.subject || '') + '" placeholder="What to send for your [Slot] ad, booking [Booking number]"></label>' +
            '<label style="grid-column:1/-1">Email message<textarea id="bkAdBody" rows="6" style="font:inherit" placeholder="Leave empty for the standard wording.">' + escapeHtml(ad.body || '') + '</textarea>' +
              '<span class="muted" style="font-weight:400">Fields you can use: [First name] [Slot] [Date] [Due date] [What to send] [How to send it] [Ad email] [Booking number] [Your business]</span></label>' +
            '<label style="grid-column:1/-1;display:flex;gap:8px;align-items:flex-start;font-weight:600"><input type="checkbox" id="bkAdOff" style="margin-top:3px"' + (!ad.mode ? ' checked' : '') + '><span>Do not ask for an ad<span class="muted" style="display:block;font-weight:400">Nobody is emailed and nothing is marked waiting for an ad.</span></span></label>' +
          '</div></div>';
      })() : '') +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkSaveRules()">Save</button> ' +
    '<button class="btn btn-secondary" onclick="bkLoadBuyerPreview()">Preview as buyer</button>' +
    '<p class="muted" style="font-size:12px;margin:10px 0 0">Applies to the booking page and its embeds. You still see everything when filling a position by hand.</p>' +
    '<p id="bkLimSentence" style="font-size:13px;margin:8px 0 0"></p>' +
    '<div id="bkBuyerPreview"></div>' +
    '</div>';
}

/* CARD 19 — AFTER BOOKING (kanban t_506b5608). Its own settings block: a simple thank-you message,
 * or a link to the owner's own https page. Only a random booking code goes to that page — never a
 * name, an email or an amount — and separate pages can be set for booked, declined and hold-expired. */
function bkAfterBookingPanel(cal) {
  var ab = (cal.settings && cal.settings.after_booking) || {};
  var mode = ab.mode || 'message';
  return '<div class="card" style="margin-bottom:18px" id="bkAfterCard">' +
    '<h3 style="margin-top:0">After booking</h3>' +
    '<p class="muted" style="margin-top:-6px">What the visitor sees once the booking is made. If payment is needed, checkout always comes first.</p>' +
    '<div class="bk-form">' +
      '<label>After a booking<select id="bkAfterMode">' +
        [['message', 'Show a thank-you message'], ['redirect', 'Send them to my own page']]
          .map(function (o) { return '<option value="' + o[0] + '"' + (mode === o[0] ? ' selected' : '') + '>' + o[1] + '</option>'; }).join('') +
      '</select></label>' +
      '<label>Thank-you message<textarea id="bkAfterMsg" rows="3">' + escapeHtml(ab.message || '') + '</textarea></label>' +
      '<label>Page after a booking is confirmed (https://)<input id="bkAfterBooked" type="url" placeholder="https://yoursite.com/thanks" value="' + escapeHtml(ab.booked_url || '') + '"><span class="muted" style="font-weight:400">Only a random booking code is added to the address (?code=). Never a name, email or amount. If your page cannot open, the booking is still saved and the confirmation email still goes out.</span></label>' +
      '<label>Page when the payment is declined (optional)<input id="bkAfterDeclined" type="url" placeholder="https://yoursite.com/declined" value="' + escapeHtml(ab.declined_url || '') + '"></label>' +
      '<label>Page when the hold runs out (optional)<input id="bkAfterExpired" type="url" placeholder="https://yoursite.com/expired" value="' + escapeHtml(ab.expired_url || '') + '"></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkSaveAfterBooking()">Save after-booking settings</button>' +
    '</div>';
}

async function bkSaveAfterBooking() {
  var v = function (id) { return (((document.getElementById(id) || {}).value) || '').trim(); };
  var body = {
    after_booking: {
      mode: v('bkAfterMode') || 'message',
      message: v('bkAfterMsg'),
      booked_url: v('bkAfterBooked'),
      declined_url: v('bkAfterDeclined'),
      expired_url: v('bkAfterExpired')
    }
  };
  try {
    await bkCall('PATCH', '/calendars/' + BK.current, { settings: body });
    bkFlash('Saved — the booking page follows this after a booking.');
  } catch (e) { bkFlash(e.message, false); }
}

/* THE WAITING LIST (kanban t_506b5608). When every time is full the booking page offers a waiting
 * list; a cancellation or an expired hold emails the first waiting person the booking link. */
function bkWaitingPanel(cal) {
  return '<div class="card" style="margin-bottom:18px" id="bkWaitingCard">' +
    '<h3 style="margin-top:0">Waiting list</h3>' +
    '<p class="muted" style="margin-top:-6px">People who asked to be told when a time opens. When a booking is cancelled or a hold runs out, the first waiting person is emailed the booking link.</p>' +
    '<div id="bkWaitingBox" class="muted">Loading…</div>' +
    '<button class="btn btn-secondary btn-sm" style="margin-top:8px" onclick="bkLoadWaiting()">↻ Refresh</button>' +
    '</div>';
}

async function bkLoadWaiting() {
  var box = document.getElementById('bkWaitingBox');
  if (!box) return;
  try {
    var d = await bkCall('GET', '/calendars/' + BK.current + '/waiting-list');
    var rows = d.entries || [];
    if (!rows.length) {
      box.innerHTML = '<p class="muted" style="margin:0">Nobody is waiting right now. When every time is full the booking page offers a waiting list.</p>';
      return;
    }
    box.innerHTML = '<table class="data-table" style="width:100%;font-size:13px"><thead><tr><th>Name</th><th>Email</th><th>Days asked</th><th>Status</th><th></th></tr></thead><tbody>' +
      rows.map(function (r) {
        var days = (r.day_from || r.day_to) ? (escapeHtml(r.day_from || '…') + ' → ' + escapeHtml(r.day_to || '…')) : 'any';
        var badge = r.status === 'waiting' ? 'Waiting' : r.status === 'offered' ? 'Told — link sent' : r.status;
        return '<tr><td>' + escapeHtml(r.name) + (r.phone ? '<br><span class="muted">' + escapeHtml(r.phone) + '</span>' : '') + '</td>' +
          '<td>' + escapeHtml(r.email) + '</td><td>' + days + '</td><td>' + escapeHtml(badge) + '</td>' +
          '<td>' + (r.status === 'waiting' ? '<button class="btn btn-secondary btn-sm" onclick="bkDropWait(\'' + esc(r.id) + '\')">Remove</button>' : '') + '</td></tr>';
      }).join('') + '</tbody></table>';
  } catch (e) {
    box.innerHTML = '<p class="muted" style="margin:0">Could not read the waiting list — ' + escapeHtml(e.message) + '</p>';
  }
}

async function bkDropWait(id) {
  try {
    await bkCall('DELETE', '/waiting-list/' + encodeURIComponent(id));
    await bkLoadWaiting();
  } catch (e) { bkFlash(e.message, false); }
}

/* CREW LINKS (kanban t_506b5608). One private link per crew member or subcontractor: their own
 * jobs only, no prices and no customer list. A code is texted to their phone on first open; the
 * link expires and can be turned off at any time. */
function bkCrewPanel(cal) {
  var res = (BK.detail && BK.detail.resources) || [];
  return '<div class="card" style="margin-bottom:18px" id="bkCrewCard">' +
    '<h3 style="margin-top:0">Crew links</h3>' +
    '<p class="muted" style="margin-top:-6px">A private link for one crew member or subcontractor: their own jobs only, no prices, no customer list. A code is texted to their phone the first time they open it. Links expire and can be turned off any time.</p>' +
    '<div class="bk-form">' +
      '<label>Who it is for<select id="bkCrewRes"><option value="">— choose a position —</option>' +
        res.map(function (r) { return '<option value="' + esc(r.id) + '">' + escapeHtml(r.name) + '</option>'; }).join('') +
      '</select></label>' +
      '<label>Their phone<input id="bkCrewPhone" type="tel" placeholder="+13215550123"></label>' +
      '<label>Expires in (days)<input id="bkCrewDays" type="number" min="1" max="365" value="14"></label>' +
    '</div>' +
    '<button class="btn btn-primary btn-sm" onclick="bkMakeCrewLink()">Make a private link</button>' +
    '<div id="bkCrewNew" style="margin-top:8px"></div>' +
    '<div id="bkCrewBox" class="muted" style="margin-top:10px">Loading…</div>' +
    '</div>';
}

async function bkMakeCrewLink() {
  var resource_id = ((document.getElementById('bkCrewRes') || {}).value) || '';
  var phone = (((document.getElementById('bkCrewPhone') || {}).value) || '').trim();
  var days = parseInt(((document.getElementById('bkCrewDays') || {}).value) || '14', 10) || 14;
  if (!resource_id) { bkFlash('Pick the crew member first.', false); return; }
  if (!phone) { bkFlash('Add the phone the code is texted to.', false); return; }
  try {
    var r = await bkCall('POST', '/calendars/' + BK.current + '/crew-links', { resource_id: resource_id, phone: phone, days: days });
    var out = document.getElementById('bkCrewNew');
    if (out) out.innerHTML = '<div style="border:1px solid #e2e8f0;border-radius:8px;padding:8px 10px;font-size:12.5px">' +
      '<strong>Copy this link now — it is shown once.</strong>' +
      '<div style="word-break:break-all;margin-top:4px"><code>' + escapeHtml(r.url) + '</code></div>' +
      '<button class="btn btn-secondary btn-sm" style="margin-top:6px" onclick="navigator.clipboard&&navigator.clipboard.writeText(\'' + esc(r.url) + '\')">Copy</button></div>';
    await bkLoadCrew();
  } catch (e) { bkFlash(e.message, false); }
}

async function bkLoadCrew() {
  var box = document.getElementById('bkCrewBox');
  if (!box) return;
  try {
    var d = await bkCall('GET', '/calendars/' + BK.current + '/crew-links');
    var rows = d.links || [];
    if (!rows.length) { box.innerHTML = '<p class="muted" style="margin:0">No crew links yet.</p>'; return; }
    box.innerHTML = '<table class="data-table" style="width:100%;font-size:13px"><thead><tr><th>Crew</th><th>Phone</th><th>Expires</th><th>Status</th><th></th></tr></thead><tbody>' +
      rows.map(function (l) {
        var state = l.revoked_at ? 'Turned off' : (new Date(l.expires_at) < new Date() ? 'Expired' : (l.verified_at ? 'Verified' : 'Waiting for first code'));
        return '<tr><td>' + escapeHtml(l.resource_name || 'Crew') + '</td><td>' + escapeHtml(l.phone) + '</td>' +
          '<td>' + escapeHtml(new Date(l.expires_at).toLocaleDateString()) + '</td><td>' + escapeHtml(state) + '</td>' +
          '<td>' + (!l.revoked_at ? '<button class="btn btn-secondary btn-sm" onclick="bkRevokeCrew(\'' + esc(l.id) + '\')">Turn off</button>' : '') + '</td></tr>';
      }).join('') + '</tbody></table>';
  } catch (e) {
    box.innerHTML = '<p class="muted" style="margin:0">Could not read the crew links — ' + escapeHtml(e.message) + '</p>';
  }
}

async function bkRevokeCrew(id) {
  try {
    await bkCall('DELETE', '/crew-links/' + encodeURIComponent(id));
    await bkLoadCrew();
    bkFlash('Link turned off — it stops working at once.');
  } catch (e) { bkFlash(e.message, false); }
}

/* WHAT THE BUYER SEES, RENDERED HERE (ZaarHub, 2026-11-23). The console used to describe the limits;
 * nobody could see their result without opening the public URL, which is exactly how a page showing
 * nothing went unnoticed. This renders the very tiles the public page gets — same builder, same caps.
 */
async function bkLoadBuyerPreview() {
  var box = document.getElementById('bkBuyerPreview');
  var sentence = document.getElementById('bkLimSentence');
  if (!box) return;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Asking the public page…</div>';
  var d;
  try { d = await API.get('/booking/calendars/' + encodeURIComponent(BK.current) + '/buyer-preview'); }
  catch (e) { box.innerHTML = '<p class="muted">Could not read the buyer view — ' + escapeHtml(e.message) + '</p>'; return; }
  if (sentence && d.view) sentence.textContent = d.view.sentence;
  var tiles = (d.tiles || []).slice(0, 40);
  box.innerHTML = '<div style="margin-top:12px;border-top:1px dashed #e2e8f0;padding-top:10px">' +
    '<strong style="font-size:13px">Preview as buyer</strong>' +
    '<p class="muted" style="font-size:12.5px;margin:4px 0 8px">' + escapeHtml((d.view || {}).sentence || '') + '</p>' +
    (tiles.length
      ? '<div style="display:flex;flex-wrap:wrap;gap:8px">' + tiles.map(function (t) {
          var price = bkMoney(t.price_cents);
          var was = (t.compare_at_price_cents && t.compare_at_price_cents > t.price_cents)
            ? '<span style="text-decoration:line-through;opacity:.6;margin-right:4px">' + bkMoney(t.compare_at_price_cents) + '</span>' : '';
          return '<div style="border:1px solid #e2e8f0;border-radius:8px;padding:8px 10px;min-width:150px">' +
            '<div style="font-weight:600;font-size:13px">' + escapeHtml(t.resource_name || 'Position') + '</div>' +
            '<div class="muted" style="font-size:12px">' + escapeHtml(new Date(t.starts_at).toLocaleDateString()) + '</div>' +
            '<div style="font-weight:700">' + was + price + '</div>' +
            '<div class="muted" style="font-size:11.5px">' + (t.remaining > 1 ? t.remaining + ' places' : 'One place') + '</div>' +
            '</div>';
        }).join('') + '</div>'
      : '<p style="color:#b45309">The buyer sees NOTHING right now. That is the same answer the public page gives — so it is not a display fault, it is inventory or the limits.</p>') +
    '</div>';
}

async function bkSaveRules() {
  function num(id) {
    var v = (document.getElementById(id).value || '').trim();
    if (!v) return null;
    var n = parseInt(v, 10);
    return isNaN(n) || n <= 0 ? null : n;
  }
  var limits = {
    max_options: num('bkLimTotal'),
    max_per_day: num('bkLimDay'),
    max_advance_days: num('bkLimAhead'),
    max_per_order: num('bkLimOrder'),
    not_before: ((document.getElementById('bkLimOpens') || {}).value || '').trim() || null,
    look_busy: parseInt(((document.getElementById('bkLimBusy') || {}).value || '0'), 10) || 0
  };
  var priceMode = ((document.getElementById('bkPriceMode') || {}).value || 'shown');
  // CARD 19 — the ad-request settings, only present on a placement calendar.
  var adMail = null;
  var adOff = document.getElementById('bkAdOff');
  if (document.getElementById('bkAdMode')) {
    adMail = adOff && adOff.checked ? {} : {
      mode: document.getElementById('bkAdMode').value,
      to: (document.getElementById('bkAdTo').value || '').trim(),
      due_days: parseInt(document.getElementById('bkAdDue').value, 10) || 2,
      subject: (document.getElementById('bkAdSubject').value || '').trim(),
      body: (document.getElementById('bkAdBody').value || '')
    };
  }
  var domains = (((document.getElementById('bkEmbedDomains') || {}).value || '')
    .split(/[\s,]+/).map(function (d) { return d.trim().toLowerCase(); }).filter(Boolean));
  // CARD 19 — the service area. Only 5-digit entries are kept; a ZIP the owner mistyped is dropped
  // rather than saved as a rule nothing can ever match.
  var pickupZips = (((document.getElementById('bkPickupZips') || {}).value || '')
    .split(/[\s,]+/).map(function (z) { return z.trim(); }).filter(function (z) { return /^\d{5}$/.test(z); }));
  var pickup = { enabled: ((document.getElementById('bkPickupOn') || {}).value || '') === '1', area_zips: pickupZips };
  // CARD 19 — the calendars this one shares time with (ticked boxes above).
  var connected = Array.prototype.slice.call(document.querySelectorAll('.bkConnCal:checked')).map(function (b) { return b.value; });
  // CARD 19 REMAINDER (kanban t_506b5608) — blocked dates, cutoff and the type-specific numbers.
  var blocked = (((document.getElementById('bkBlockedDates') || {}).value || '')
    .split(/[\s,]+/).map(function (d) { return d.trim(); }).filter(Boolean));
  var hoursOf = function (id) {
    var v = ((document.getElementById(id) || {}).value || '').trim();
    var n = parseInt(v, 10);
    return isNaN(n) || n < 0 ? 0 : n;
  };
  var cutoff = { cancel_hours: hoursOf('bkCancelCut'), reschedule_hours: hoursOf('bkReschedCut') };
  try {
    var payload = { limits: limits, price_display: priceMode, embed_domains: domains, pickup: pickup, connected_calendars: connected, blocked_dates: blocked, cutoff: cutoff };
    if (document.getElementById('bkProjectDays')) {
      payload.project = { days: num('bkProjectDays') || 1 };
    }
    if (document.getElementById('bkServiceSkills') || document.getElementById('bkServiceTravel')) {
      payload.service_call = {
        required_skills: (((document.getElementById('bkServiceSkills') || {}).value || '')
          .split(',').map(function (s) { return s.trim(); }).filter(Boolean)),
        travel_min: parseInt(((document.getElementById('bkServiceTravel') || {}).value || '0'), 10) || 0
      };
    }
    if (adMail !== null) payload.ad_mail = adMail;
    await bkCall('PATCH', '/calendars/' + BK.current, { settings: payload });
    await bkOpenDetail(BK.current, true);
    bkRender();
    bkFlash('Saved — the booking page follows these rules.');
  } catch (e) { bkFlash(e.message, false); }
}
function bkBack() { BK.current = null; BK.detail = null; bkRender(); }

/* WHAT THE FORM ASKS (David, 2026-11-23): "can I make some of them mandatory and the other optional".
 * Name, email and phone are captured by the booking itself — locked, so they can never be removed and
 * a booking always has a way to reach the person. Anything else is a question here, with a required
 * flag, and the SERVER refuses an order that leaves a mandatory answer empty. */
function bkFormPanel() {
  var d = BK.formFields;
  if (!d) return '';
  var builtin = (d.builtin || []).map(function (f) {
    return '<tr><td>' + escapeHtml(f.label) + '</td><td><span class="badge">always</span></td>' +
      '<td class="muted" style="font-size:12px">' + escapeHtml(f.why || '') + '</td><td></td></tr>';
  }).join('');
  var rows = (d.fields || []).map(function (f) {
    return '<tr><td><strong>' + escapeHtml(f.label) + '</strong><div class="muted" style="font-size:11.5px">' + escapeHtml(f.key) + '</div></td>' +
      '<td>' + (f.required ? '<span style="color:#b45309">Required</span>' : '<span class="muted">Optional</span>') + '</td>' +
      '<td class="muted" style="font-size:12px">' + escapeHtml(f.kind || 'text') + '</td>' +
      '<td style="white-space:nowrap">' +
        '<button class="btn btn-secondary btn-sm" onclick="bkToggleFieldRequired(\'' + f.id + '\', ' + (!f.required) + ')">Make ' + (f.required ? 'optional' : 'required') + '</button> ' +
        '<button class="btn btn-secondary btn-sm" onclick="bkDeleteField(\'' + f.id + '\')">Remove</button>' +
      '</td></tr>';
  }).join('');
  return '<div class="card" style="margin-bottom:18px">' +
    '<h3 style="margin-top:0">What the form asks the booker</h3>' +
    '<p class="muted" style="margin-top:-6px">A booking always captures the name, the email and the phone — those cannot be removed. Add anything else you need, and mark it required if a booking must not be accepted without it.</p>' +
    '<table class="table"><thead><tr><th>Question</th><th>Answer</th><th>Type</th><th></th></tr></thead><tbody>' + builtin + rows + '</tbody></table>' +
    '<div class="bk-form" style="margin-top:12px">' +
      '<label>New question<input id="bkFieldLabel" placeholder="Company name"></label>' +
      '<label>Required?<select id="bkFieldRequired"><option value="1">Yes — cannot book without it</option><option value="0">No — optional</option></select></label>' +
    '</div>' +
    '<button class="btn btn-primary btn-sm" onclick="bkAddField()">Add question</button>' +
    '<span class="bk-flash" id="bkFieldFlash"></span>' +
    '</div>';
}

function bkFieldFlash(msg, ok) {
  var el = document.getElementById('bkFieldFlash');
  if (!el) { bkFlash(msg, ok); return; }
  el.textContent = msg;
  el.className = 'bk-flash ' + (ok === false ? 'bad' : 'good');
  setTimeout(function () { el.textContent = ''; }, 6000);
}

/* Rename a calendar and/or change the address it answers on, then reload so the list shows the truth. */
async function bkSaveCalAddress() {
  // The sponsor tag rides with the name and address: one save, three fields, so a calendar can be made to
  // feed its city's sponsor list without a second screen or a raw API call.
  var name = ((document.getElementById('bkCalName') || {}).value || '').trim();
  var slug = ((document.getElementById('bkCalSlug') || {}).value || '').trim().toLowerCase();
  var flash = document.getElementById('bkCalAddrFlash');
  var say = function (msg, ok) {
    if (!flash) { bkFlash(msg, ok); return; }
    flash.textContent = msg;
    flash.className = 'bk-flash ' + (ok === false ? 'bad' : 'good');
  };
  if (!name) { say('The calendar needs a name.', false); return; }
  if (slug && !/^[a-z0-9-]{3,60}$/.test(slug)) { say('The address uses letters, numbers and dashes only.', false); return; }
  try {
    var tagEl = document.getElementById('bkCalSponsorTag');
    var tag = tagEl ? (tagEl.value || '').trim() : null;
    await API.patch('/booking/calendars/' + encodeURIComponent(BK.current), {
      name: name,
      slug: slug || undefined,
      // Sent as '' to CLEAR it, or the name to set it. Absent would mean "leave alone", which is why the
      // field is always read from the page rather than omitted.
      sponsor_tag: tag === null ? undefined : tag
    });
    // Reload the LIST as well as the detail: a stale row label is what sent a rename hunt in circles.
    await bkInit();
    await bkOpenDetail(BK.current, true);
    bkRender();
    say('Saved — the link below is the new address. Anything published with the old one will not open.', true);
  } catch (e) { say(e.message, false); }
}

async function bkLoadFormFields() {
  try { BK.formFields = await API.get('/booking/calendars/' + encodeURIComponent(BK.current) + '/form-fields'); }
  catch (e) { BK.formFields = null; }
}

async function bkAddField() {
  var label = ((document.getElementById('bkFieldLabel') || {}).value || '').trim();
  if (!label) { bkFieldFlash('Type the question you want to ask.', false); return; }
  var required = (document.getElementById('bkFieldRequired') || {}).value === '1';
  try {
    await API.post('/booking/calendars/' + encodeURIComponent(BK.current) + '/form-fields', { label: label, required: required });
    await bkLoadFormFields();
    bkRender();
    bkFieldFlash('Added — ' + label + (required ? ' (required).' : ' (optional).'), true);
  } catch (e) { bkFieldFlash(e.message, false); }
}

async function bkToggleFieldRequired(id, required) {
  try {
    await API.patch('/booking/form-fields/' + encodeURIComponent(id), { required: required });
    await bkLoadFormFields();
    bkRender();
    bkFieldFlash('Saved — that answer is now ' + (required ? 'required.' : 'optional.'), true);
  } catch (e) { bkFieldFlash(e.message, false); }
}

function bkDeleteField(id) {
  confirmThen('Remove this booking question? Answers already given stay on their bookings.', async function () {
    try {
      await API.delete('/booking/form-fields/' + encodeURIComponent(id));
      await bkLoadFormFields();
      bkRender();
      bkFieldFlash('Question removed. Answers already given stay on their bookings.', true);
    } catch (e) { bkFieldFlash(e.message, false); }
  });
}

/* GETTING PAID — the default for this calendar, and where each product's own checkout goes.
 *
 * The product's checkout wins; this is what applies to any product that has not set one. Both are
 * shown here so an owner can see the whole payment story on one screen instead of wondering why a
 * product is or is not taking money.
 */
/* WHERE EACH OF YOUR ADDRESSES SENDS A VISITOR (David, 2026-11-25).
 *
 * "That feature should be found anywhere that users put their custom domain, even sender domain." So this
 * lists EVERY address the account owns — the account booking address, each account address, each
 * calendar's own address and each sending domain — with one destination box each. A sending domain opens
 * to nothing at all without one, which is exactly what looks broken to whoever types it.
 */
/**
 * bkDateRangePanel — what a DATE-RANGE calendar actually offers (2026-12-10).
 *
 * This kind is sold by the day: the customer picks a start and an end date on the booking page and
 * each open day is filled from the position's capacity. There are no dated positions to publish, so
 * the generator panel that used to render here (and whose button the server refuses with "slots can
 * only be generated on inventory calendars") is replaced by this explanation. No controls: price and
 * capacity live in the position card above, and the dates come from the calendar itself.
 */
function bkDateRangePanel() {
  return '<div class="card" style="margin-bottom:18px" data-booking-role="date-range-note">' +
    '<h3 style="margin-top:0">How this calendar is booked</h3>' +
    '<p class="muted" style="margin-top:-6px">Your client picks a start date and an end date on your booking page, ' +
      'and each open day is sold from the position’s capacity and price. ' +
      'There are no dated positions to generate for this kind — dates are open as soon as a position exists and is priced.</p>' +
    '</div>';
}

function bkRedirectPanel() {
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Where your addresses send visitors</h3>' +
    '<p class="muted" style="margin-top:-6px">Anyone who opens one of these addresses is sent to the destination you set. ' +
      'This is served by the web server, so it keeps working while the app restarts. Leave a box empty for no redirect.</p>' +
    '<div id="bkRedirectList"><div class="loading-wrap"><div class="spinner"></div> Loading addresses…</div></div></div>';
}

async function bkLoadRedirects() {
  const box = document.getElementById('bkRedirectList');
  if (!box) return;
  try {
    const r = await API.get('/domain-redirects');
    const rows = r.addresses || [];
    if (!rows.length) { box.innerHTML = '<p class="muted">No addresses yet — add an account or custom domain and they appear here.</p>'; return; }
    box.innerHTML = rows.map(function (a, i) {
      const target = a.sends_visitors_to || '';
      return '<div class="paystep" style="margin-bottom:10px">' +
        '<div class="when">' + escapeHtml(a.source || 'address') + '</div>' +
        '<div class="what" style="margin-bottom:6px">' + escapeHtml(a.host) +
          (target ? ' <span class="badge">redirects</span>' : '') + '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
          '<input id="bkRedir' + i + '" placeholder="https://your-main-site.com  or  /pricing" value="' + escapeHtml(target) + '" style="flex:1;min-width:220px">' +
          '<select id="bkRedirCode' + i + '" style="width:110px">' +
            '<option value="302"' + ((a.status_code || 302) === 302 ? ' selected' : '') + '>302</option>' +
            '<option value="301"' + (a.status_code === 301 ? ' selected' : '') + '>301</option>' +
          '</select>' +
          '<button class="btn btn-primary btn-sm" onclick="bkSaveRedirect(' + i + ', ' + JSON.stringify(a.host).replace(/"/g, '&quot;') + ')">Save</button>' +
          (target ? '<button class="btn btn-secondary btn-sm" onclick="bkRemoveRedirect(' + JSON.stringify(a.host).replace(/"/g, '&quot;') + ')">Remove</button>' : '') +
        '</div>' +
        '<div class="muted" style="font-size:12px;margin-top:6px">' +
          (target ? 'Visitors go to ' + escapeHtml(target) : 'Nothing there yet — the address answers with no page.') + '</div>' +
      '</div>';
    }).join('');
  } catch (e) {
    box.innerHTML = '<p class="muted">Could not read the addresses: ' + escapeHtml(e.message) + '</p>';
  }
}

async function bkSaveRedirect(i, host) {
  var box = document.getElementById('bkRedir' + i);
  var code = document.getElementById('bkRedirCode' + i);
  var target = box ? String(box.value || '').trim() : '';
  if (!target) { bkFlash('Type a destination, or use Remove to stop redirecting.', false); return; }
  try {
    await API.put('/domain-redirects', { host: host, target_url: target, status_code: parseInt(code.value, 10) || 302 });
    await bkLoadRedirects();
    bkFlash('Saved — ' + host + ' now sends visitors to ' + target, true);
  } catch (e) { bkFlash(e.message, false); }
}

async function bkRemoveRedirect(host) {
  if (!confirmThen('Stop redirecting ' + host + ' to this booking page? That address stops working straight away.')) return;
  try {
    await API.delete('/domain-redirects/' + encodeURIComponent(host));
    await bkLoadRedirects();
    bkFlash('Removed.', true);
  } catch (e) { bkFlash(e.message, false); }
}

function bkPayPanel(cal) {
  var own = (cal.settings && cal.settings.checkout_url) || '';
  var withOwn = ((BK.detail && BK.detail.resources) || []).filter(function (r) { return r.checkout_embed; }).length;
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Getting paid</h3>' +
    '<p class="muted" style="margin-top:-6px">The payment is taken <strong>inside the booking page</strong> in a panel that slides up — ' +
      'the buyer is never sent to another site. Set a checkout per product below; this is the default for products that have none.</p>' +
    '<div class="bk-form">' +
      '<label style="grid-column:1/-1">Checkout link or embed code' +
        '<textarea id="bkCalPay" rows="3" placeholder="https://checkout.example.com/… or <iframe src=&quot;https://…&quot;>">' +
          escapeHtml(cal.payment_embed || own) + '</textarea>' +
        '<span class="muted" style="font-weight:400">Only the https address is used; nothing pasted here runs as code. Leave empty for no checkout.</span></label>' +
      '<label>When the buyer pays' +
        '<select id="bkCalPayMode">' +
          '<option value=""' + (!cal.payment_mode ? ' selected' : '') + '>Follow the calendar type (appointments before, newsletter slots after)</option>' +
          '<option value="before"' + (cal.payment_mode === 'before' ? ' selected' : '') + '>Before — pay to secure the booking</option>' +
          '<option value="after"' + (cal.payment_mode === 'after' ? ' selected' : '') + '>After — pay on the confirmation</option>' +
        '</select></label>' +
    '</div>' +
    '<button class="btn btn-primary btn-sm" onclick="bkSavePay()">Save payment settings</button>' +
    '<span class="bk-flash" id="bkPayFlash"></span>' +
    // WHAT TO PASTE INTO THE PROVIDER (2026-11-25). Without this the loop cannot be closed: the
    // provider needs an address to post to and a key to post with, and the owner needs to see the
    // reference the checkout carries. Shown, copyable, rotatable.
    '<div id="bkPayWire" style="margin-top:14px"></div>' +
    '<p class="muted" style="font-size:12px;margin-top:10px">' +
      (withOwn ? withOwn + ' product(s) here have their own checkout, which overrides this. ' : '') +
      'A product with its own checkout shows it in <em>What clients can book</em>.</p>' +
    '</div>';
}

async function bkLoadPayWire() {
  var box = document.getElementById('bkPayWire');
  if (!box) return;
  try {
    var w = await API.get('/booking/calendars/' + encodeURIComponent(BK.current) + '/payment-wiring');
    box.innerHTML = '<h4 style="margin:0 0 6px">Tell your payment provider</h4>' +
      '<p class="muted" style="font-size:12.5px;margin:0 0 8px">Paste these two into GrooveSell (or any provider). ' +
        'The booking page adds <code>?ref=&lt;booking id&gt;</code> to the checkout address, so the sale comes back to the right booking.</p>' +
      '<div class="bk-form">' +
        '<label style="grid-column:1/-1">Webhook URL<input readonly value="' + escapeHtml(w.url) + '" onclick="this.select()"></label>' +
        '<label style="grid-column:1/-1">Key<input readonly value="' + escapeHtml(w.key) + '" onclick="this.select()">' +
          '<span class="muted" style="font-weight:400">Sent as the <code>' + escapeHtml(w.header) + '</code> header (or a key field in the body).</span></label>' +
      '</div>' +
      '<button class="btn btn-secondary btn-sm" onclick="bkRotatePayKey()">Make a new key</button>' +
      '<p class="muted" style="font-size:12px;margin-top:8px">A new key stops the old one immediately &mdash; do it if the key ever leaks.</p>';
  } catch (e) {
    box.innerHTML = '<p class="muted" style="font-size:12.5px">Could not read the payment wiring: ' + escapeHtml(e.message) + '</p>';
  }
}

async function bkRotatePayKey() {
  if (!confirmThen('Make a new key? The old one stops working immediately, so paste the new one into your provider.')) return;
  try {
    await API.post('/booking/calendars/' + encodeURIComponent(BK.current) + '/payment-wiring/rotate', {});
    await bkLoadPayWire();
  } catch (e) { bkFlash(e.message, false); }
}

async function bkSavePay() {
  var flash = document.getElementById('bkPayFlash');
  var say = function (m, ok) { if (flash) { flash.textContent = m; flash.className = 'bk-flash ' + (ok === false ? 'bad' : 'good'); } };
  try {
    await API.patch('/booking/calendars/' + encodeURIComponent(BK.current), {
      payment_embed: ((document.getElementById('bkCalPay') || {}).value || '').trim(),
      payment_mode: ((document.getElementById('bkCalPayMode') || {}).value || '').trim()
    });
    await bkOpenDetail(BK.current, true);
    bkRender();
    say('Saved — the booking page uses this immediately.', true);
  } catch (e) { say(e.message, false); }
}

function bkResourcePanel(res, kind) {
  // The label must match what the operator types: dollars, not cents (David, 2026-12-01).
  const priceLabel = kind === 'date_range' ? 'Price per day ($)' : 'Price ($)';
  const rows = res.map(function (r) {
    return '<tr><td><strong>' + escapeHtml(r.name) + '</strong>' +
      (r.exclusive ? ' <span class="badge" title="Closes every other position on a date this one is sold">Exclusive</span>' : '') + '</td>' +
      '<td>' + bkPriceCell(r) + '</td>' +
      '<td>' + (r.duration_min || 0) + ' min</td>' +
      '<td>' + (r.capacity || 1) + '</td>' +
      '<td style="white-space:nowrap">' +
        '<button class="btn btn-secondary btn-sm" onclick="event.stopPropagation();bkEditResource(\'' + r.id + '\')">Edit</button> ' +
        '<button class="btn btn-secondary btn-sm" onclick="event.stopPropagation();bkDeleteResource(\'' + r.id + '\', ' + JSON.stringify(r.name).replace(/"/g, '&quot;') + ')">Delete</button> ' +
        '<button class="btn btn-secondary btn-sm" onclick="bkEditSlotPrices(\'' + r.id + '\')">Slots</button></td></tr>';
  }).join('');
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">What clients can book</h3>' +
    (res.length ? '<table class="table"><thead><tr><th>Name</th><th>' + priceLabel + '</th><th>Length</th><th>Places</th><th></th></tr></thead><tbody>' + rows + '</tbody></table>'
                : '<p class="muted">Nothing bookable yet. Add the first one below.</p>') +
    '<div class="bk-form" id="bkResAddForm" style="margin-top:12px">' +
      '<label>Name<input id="bkResName" placeholder="' + (kind === 'inventory' ? 'Top sponsor' : kind === 'date_range' ? 'Featured listing 30 days' : 'Discovery call') + '"></label>' +
      '<label>' + priceLabel + '<input id="bkResPrice" type="number" min="0" step="0.01" inputmode="decimal" value="' + (kind === 'appointment' ? '0' : '200.00') + '"><span class="muted" style="font-weight:400">In dollars and cents — type 135 for $135.00</span></label>' +
      // THE "WAS" PRICE (2026-11-23): a founders rate needs the old figure beside it. Display only —
      // the amount charged is always the price above, and this never reaches pricing or checkout.
      '<label>Compare-at price ($)<input id="bkResCompare" type="number" min="0" step="0.01" inputmode="decimal" placeholder="leave empty for none">' +
        '<span class="muted" style="font-weight:400">Shown struck through beside the price, only when it is higher. Clients are charged the price above.</span></label>' +
      '<label>Length (min)<input id="bkResDur" type="number" value="' + (kind === 'appointment' ? 30 : 60) + '"></label>' +
      // THE ARTWORK SPEC (ZaarHub, 2026-11-24): the confirmation email states it, so it belongs to the
      // position rather than being hardcoded per product name in a mail template.
      // THE CHECKOUT BELONGS TO THE PRODUCT (David, 2026-11-24): "we have multiple different
      // newsletters and it's priced differently... in the product section is where we connected to a
      // certain checkout link or embed." Empty here means the calendar's default is used.
      '<label style="grid-column:1/-1">Checkout for this product &mdash; link or embed code' +
        '<textarea id="bkResPay" rows="3" placeholder="https://checkout.example.com/… or <iframe src=&quot;https://…&quot;>"></textarea>' +
        '<span class="muted" style="font-weight:400">Pasted in, and shown INSIDE your booking page in a panel that slides up — the buyer is never sent to another site. Only the https address is used; nothing you paste runs as code. Leave empty to use the calendar&rsquo;s default.</span></label>' +
      '<label>When this product is paid for' +
        '<select id="bkResPayMode">' +
          '<option value="">Use the calendar&rsquo;s setting</option>' +
          '<option value="before">Before &mdash; pay to secure the booking (a consultant&rsquo;s time)</option>' +
          '<option value="after">After &mdash; pay on the confirmation (a newsletter slot)</option>' +
        '</select></label>' +
      '<label>Artwork size<input id="bkResSize" placeholder="600x150">' +
        '<span class="muted" style="font-weight:400">Stated in the confirmation email. Leave empty if a sponsor can send any size.</span></label>' +
      '<label>Places<input id="bkResCap" type="number" value="1" min="1"></label>' +
      // CARD 19 — WHICH DAYS THIS SLOT RUNS. A "Monday deal" must never be offered on a Tuesday;
      // the server drops every date whose weekday is not ticked here.
      '<label>Runs on<select id="bkResRunsOn"><option value="all">Every open day</option>' +
        ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday']
          .map(function (d, i) { return '<option value="' + i + '">' + d + ' only</option>'; }).join('') +
      '</select><span class="muted" style="font-weight:400">Pick one day for a Monday deal or a Friday feature.</span></label>' +
      '<label>Padding after (min)<input id="bkResBuf" type="number" value="0" min="0"></label>' +
      '<label>Spacing (min)<input id="bkResInterval" type="number" value="' + (kind === 'appointment' ? 30 : 60) + '"></label>' +
      // EXCLUSIVE (2026-11-23): a Full Takeover sells all four positions in one issue. Without this, the
      // takeover and the four individual slots could all be sold on the same date — the same inventory
      // twice. It blocks in BOTH directions: every other position on a date this one is sold, and this
      // one when anything else sells that date.
      '<label style="grid-column:1/-1;display:flex;gap:8px;align-items:flex-start;font-weight:600">' +
        '<input type="checkbox" id="bkResExclusive" style="margin-top:3px">' +
        '<span>Exclusive &mdash; closes every other position on a date this one is sold, and is itself closed ' +
        'when another position sells that date.<span class="muted" style="display:block;font-weight:400">' +
        'Use it for a Full Takeover. Two ordinary positions on one date are unaffected.</span></span></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkAddResource()">Add</button></div>';
}

/* The price column, and whether a "was" price is honest: only when it is strictly higher. */
function bkPriceCell(r) {
  const was = r.compare_at_price_cents;
  const mine = (r.price_cents || 0);
  let out = bkMoney(mine);
  if (was != null && was > mine) {
    out = '<span style="text-decoration:line-through;opacity:.65">' + bkMoney(was) + '</span> ' + out;
  }
  return out;
}

/* A POSITION CAN BE CORRECTED OR REMOVED (ZaarHub, 2026-11-23). A mis-priced slot used to be
 * un-fixable once created: every row's only control was "Slots", so the price could not be changed and
 * the row could not be deleted without rebuilding the calendar. Edit loads the row into the form above
 * and the button turns into "Save changes"; Delete asks first, and the server refuses while a live
 * booking depends on it. */
function bkResourceById(id) {
  var list = (BK.detail && BK.detail.resources) || [];
  return list.filter(function (r) { return String(r.id) === String(id); })[0] || null;
}

function bkEditResource(id) {
  var r = bkResourceById(id);
  if (!r) { bkFlash('That position is no longer on this calendar.', false); return; }
  BK.editing = id;
  var set = function (elId, v) { var el = document.getElementById(elId); if (el) el.value = (v == null ? '' : v); };
  set('bkResName', r.name);
  // DOLLARS IN THE FORM, CENTS ON THE WIRE (David, 2026-12-01: "why are the price points still in
  // cents? it should be in dollars"). The API stores integer cents — correct for money — but an
  // operator types and reads dollars, so the form converts at both edges. Before this, editing a
  // $135.00 position showed 13500 and typing 135 charged $1.35.
  set('bkResPrice', ((r.price_cents || 0) / 100).toFixed(2));
  set('bkResCompare', (r.compare_at_price_cents == null ? '' : (r.compare_at_price_cents / 100).toFixed(2)));
  set('bkResDur', r.duration_min);
  set('bkResCap', r.capacity);
  set('bkResBuf', r.buffer_min);
  set('bkResInterval', r.slot_interval_min);
  var ex = document.getElementById('bkResExclusive'); if (ex) ex.checked = !!r.exclusive;
  set('bkResSize', r.size);
  set('bkResPay', r.checkout_embed);
  set('bkResPayMode', r.payment_mode || '');
  var btn = document.querySelector('#bkWrap button[onclick="bkAddResource()"]');
  if (btn) {
    btn.textContent = 'Save changes';
    btn.setAttribute('onclick', 'bkSaveResource()');
  }
  var cancel = document.getElementById('bkResCancel');
  if (!cancel) {
    var holder = document.getElementById('bkResEditNote');
    if (!holder) {
      holder = document.createElement('div');
      holder.id = 'bkResEditNote';
      holder.className = 'muted';
      holder.style.cssText = 'margin-top:8px;font-size:12.5px';
      var form = document.getElementById('bkResAddForm');
      if (form) form.parentNode.insertBefore(holder, form.nextSibling);
    }
    holder.innerHTML = 'Editing <b>' + escapeHtml(r.name) + '</b> — change what you need and press Save changes. ' +
      '<a href="#" onclick="event.preventDefault();bkCancelResourceEdit()">Cancel</a>';
  }
  (function () {
    var sel = document.getElementById('bkResRunsOn');
    if (sel) {
      var days = (r.metadata && r.metadata.runs_on) || [];
      sel.value = days.length ? String(days[0]) : 'all';
    }
  })();
  bkFlash('Editing “' + r.name + '”. Change the values and press Save changes.');
}

async function bkSaveResource() {
  var id = BK.editing;
  var name = ((document.getElementById('bkResName') || {}).value || '').trim();
  if (!id) return;
  if (!name) { bkFlash('Give it a name.', false); return; }
  try {
    await bkCall('PATCH', '/resources/' + encodeURIComponent(id), bkResourceBody(name));
    BK.editing = null;
    await bkInit();
    if (BK.current) { await bkOpenDetail(BK.current, true); bkRender(); }
    bkFlash('Saved — the booking page uses the new values.');
  } catch (e) { bkFlash(e.message, false); }
}

function bkRunsOnMeta(existing) {
  var el = document.getElementById('bkResRunsOn');
  var v = el ? String(el.value || 'all') : 'all';
  var out = Object.assign({}, (existing && typeof existing === 'object' && !Array.isArray(existing)) ? existing : {});
  if (v === 'all' || v === '') { delete out.runs_on; } else { out.runs_on = [Number(v)]; }
  return out;
}
function bkResourceBody(name) {
  var num = function (id, dflt) {
    var el = document.getElementById(id);
    var raw = el ? String(el.value || '').trim() : '';
    if (raw === '') return dflt;
    var n = parseInt(raw, 10);
    return isNaN(n) ? dflt : n;
  };
  // MONEY IS NOT AN INTEGER (measured live 2026-12-07). `num` parses with parseInt, which is right
  // for counts (duration, capacity, buffer, interval) and wrong for a price. Two defects came out of
  // reusing it here: `price_cents` read 135.50 as 135 (fifty cents dropped on every edit), and the
  // compare-at field — labelled "Compare-at price ($)" and pre-filled with cents/100 — was sent to
  // the API as DOLLARS-IN-CENTS, so a $149.99 "was" price reached the public booking page as $1.49.
  // Both money fields now go through one helper that reads dollars and answers cents, exactly like
  // the ADD path below does.
  var money = function (id) {
    var el = document.getElementById(id);
    var raw = el ? String(el.value || '').trim() : '';
    if (raw === '') return null;
    var n = parseFloat(raw);
    return isNaN(n) ? null : Math.round(n * 100);
  };
  var priceCents = money('bkResPrice');
  var editing = (BK.detail && BK.detail.resources || []).find(function (r) { return r.id === BK.editing; });
  return {
    name: name,
    metadata: bkRunsOnMeta(editing && editing.metadata),
    price_cents: priceCents === null ? 0 : priceCents,
    compare_at_price_cents: money('bkResCompare'),
    duration_min: num('bkResDur', 30),
    capacity: num('bkResCap', 1),
    buffer_min: num('bkResBuf', 0),
    slot_interval_min: num('bkResInterval', 30),
    // Sent on every save, so unticking it in the form actually clears it.
    exclusive: !!(document.getElementById('bkResExclusive') || {}).checked,
    size: ((document.getElementById('bkResSize') || {}).value || '').trim() || null,
    checkout_embed: ((document.getElementById('bkResPay') || {}).value || '').trim() || null,
    payment_mode: ((document.getElementById('bkResPayMode') || {}).value || '').trim() || null
  };
}

/* Cancel leaves the form ready for a NEW position, not the one that was being edited. */
function bkCancelResourceEdit() {
  BK.editing = null;
  ['bkResName', 'bkResCompare', 'bkResSize', 'bkResPay'].forEach(function (i) { var el = document.getElementById(i); if (el) el.value = ''; });
  var pm = document.getElementById('bkResPayMode'); if (pm) pm.value = '';
  var ex = document.getElementById('bkResExclusive'); if (ex) ex.checked = false;
  var btn = document.querySelector('#bkWrap button[onclick="bkSaveResource()"]');
  if (btn) { btn.textContent = 'Add'; btn.setAttribute('onclick', 'bkAddResource()'); }
  var note = document.getElementById('bkResEditNote');
  if (note) note.innerHTML = '';
  bkFlash('Edit cancelled.');
}

function bkDeleteResource(id, name) {
  confirmThen('Remove “' + name + '” from what clients can book? Its open dates go with it. If any booking is still live against it, this is refused and tells you how many.', async function () {
    try {
      var r = await bkCall('DELETE', '/resources/' + encodeURIComponent(id));
      await bkInit();
      if (BK.current) { await bkOpenDetail(BK.current, true); bkRender(); }
      bkFlash(r.message || 'Removed.', true);
    } catch (e) { bkFlash(e.message, false); }
  });
}

async function bkAddResource() {
  const name = (document.getElementById('bkResName').value || '').trim();
  if (!name) { bkFlash('Give it a name.', false); return; }
  try {
    await bkCall('POST', '/calendars/' + BK.current + '/resources', {
      name: name,
      // dollars typed by the operator, cents on the wire
      price_cents: Math.round((parseFloat(document.getElementById('bkResPrice').value) || 0) * 100),
      compare_at_price_cents: (function () {
        const v = (document.getElementById('bkResCompare').value || '').trim();
        return v === '' ? null : Math.round((parseFloat(v) || 0) * 100);
      })(),
      duration_min: parseInt(document.getElementById('bkResDur').value, 10) || 30,
      capacity: parseInt(document.getElementById('bkResCap').value, 10) || 1,
      metadata: bkRunsOnMeta({}),
      buffer_min: parseInt(document.getElementById('bkResBuf').value, 10) || 0,
      slot_interval_min: parseInt(document.getElementById('bkResInterval').value, 10) || 30,
      exclusive: !!(document.getElementById('bkResExclusive') || {}).checked,
      size: ((document.getElementById('bkResSize') || {}).value || '').trim() || null,
      checkout_embed: ((document.getElementById('bkResPay') || {}).value || '').trim() || null,
      payment_mode: ((document.getElementById('bkResPayMode') || {}).value || '').trim() || null
    });
    await bkOpenDetail(BK.current, true); bkRender(); bkFlash('Added.');
  } catch (e) { bkFlash(e.message, false); }
}

/* ---- open hours (appointment) ----------------------------------------------------------------- */
const BK_DAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

function bkHoursPanel() {
  const rows = BK_DAYS.map(function (d, i) {
    return '<tr><td>' + d + '</td>' +
      '<td><input id="bkFrom' + i + '" type="time" value="09:00"></td>' +
      '<td><input id="bkTo' + i + '" type="time" value="17:00"></td>' +
      '<td><input id="bkOn' + i + '" type="checkbox" checked></td></tr>';
  }).join('');
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Open hours</h3>' +
    '<p class="muted" style="margin-top:-6px">Set the hours once, then use the shortcuts so a week is two clicks.</p>' +
    '<label style="display:flex;gap:8px;align-items:center;margin:8px 0"><input id="bkSameEveryDay" type="checkbox" onchange="bkApplyToAllDays()"> Same hours every weekday</label>' +
    '<table class="table"><thead><tr><th>Day</th><th>From</th><th>To</th><th>Open</th></tr></thead><tbody>' + rows + '</tbody></table>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px">' +
      '<button class="btn btn-secondary btn-sm" onclick="bkCopyMonday()">Copy Monday to Tue–Fri</button>' +
      '<button class="btn btn-primary btn-sm" onclick="bkSaveHours()">Save hours</button>' +
    '</div>' +
    '<p class="muted" style="font-size:12px;margin-bottom:0">Hours are saved per bookable item. Pick one below to apply them.</p>' +
    '<div id="bkHoursTarget"></div></div>';
}

function bkApplyToAllDays() {
  const on = document.getElementById('bkSameEveryDay').checked;
  if (!on) return;
  const f = document.getElementById('bkFrom0').value, t = document.getElementById('bkTo0').value;
  for (let i = 1; i < 5; i++) { document.getElementById('bkFrom' + i).value = f; document.getElementById('bkTo' + i).value = t; }
}

function bkCopyMonday() {
  const f = document.getElementById('bkFrom0').value, t = document.getElementById('bkTo0').value;
  for (let i = 1; i < 5; i++) {
    document.getElementById('bkFrom' + i).value = f; document.getElementById('bkTo' + i).value = t;
    document.getElementById('bkOn' + i).checked = true;
  }
  bkFlash('Monday copied to Tuesday–Friday.');
}

async function bkSaveHours() {
  const res = (BK.detail && BK.detail.resources) || [];
  if (!res.length) { bkFlash('Add a bookable item first — hours belong to one.', false); return; }
  const rid = window.BK_HOURS_RESOURCE || res[0].id;
  const rules = [];
  for (let i = 0; i < 7; i++) {
    if (!document.getElementById('bkOn' + i).checked) continue;
    const f = document.getElementById('bkFrom' + i).value, t = document.getElementById('bkTo' + i).value;
    if (!f || !t || f >= t) continue;
    rules.push({ weekday: i, start_time: f + ':00', end_time: t + ':00' });
  }
  try {
    await bkCall('PUT', '/resources/' + rid + '/availability-rules', rules);
    bkFlash('Hours saved — ' + rules.length + ' open block' + (rules.length === 1 ? '' : 's') + '.');
  } catch (e) { bkFlash(e.message, false); }
}

/* ---- dated slots (inventory / date_range) ------------------------------------------------------ */
function bkSlotsPanel(res) {
  if (!res.length) return '<div class="card" style="margin-bottom:18px"><p class="muted">Add a bookable item first — slots belong to one.</p></div>';
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Generate dated slots</h3>' +
    '<p class="muted" style="margin-top:-6px">One run fills a whole quarter. Running it again never duplicates a position.</p>' +
    // WHICH POSITIONS (measured 2026-11-23): the generator had no position selector at all and always
    // took the first one, so three of four products could never be given dates. Every position is
    // listed with a tick, all ticked by default, and the run reports what each position got.
    '<div class="bk-form">' +
      '<label style="grid-column:1/-1">Positions to fill' +
        '<div style="display:flex;flex-wrap:wrap;gap:12px;margin-top:6px">' +
          '<label style="display:flex;gap:6px;align-items:center;font-weight:600">' +
            '<input type="checkbox" id="bkGenAll" checked onchange="bkGenToggleAll(this.checked)"> All positions</label>' +
          res.map(function (r) {
            return '<label style="display:flex;gap:6px;align-items:center;font-weight:400">' +
              '<input type="checkbox" class="bk-gen-res" value="' + r.id + '" checked> ' +
              escapeHtml(r.name) + ' <span class="muted">' + bkMoney(r.price_cents) + '</span></label>';
          }).join('') +
        '</div>' +
        '<span class="muted" style="font-weight:400">Each position keeps its own price unless you type one below. Clear the price box to use the position&rsquo;s price.</span>' +
      '</label>' +
      '<label>From<input id="bkGenFrom" type="date"></label>' +
      '<label>To<input id="bkGenTo" type="date"></label>' +
      '<label>Weekdays<input id="bkGenDays" value="1,3" placeholder="0=Mon … 6=Sun, e.g. 1,3"></label>' +
      '<label>Time<input id="bkGenTime" type="time" value="07:00"></label>' +
      // A TYPED PRICE OVERRIDES; A BLANK BOX MEANS "USE THE POSITION'S PRICE" (2026-11-23). Clearing
      // this box used to generate $0.00 dates, and a repeat run could not correct them.
      '<label>Price (cents)<input id="bkGenPrice" type="number" min="1" placeholder="leave empty to use the position price">' +
        '<span class="muted" style="font-weight:400">Only a typed number overrides the position&rsquo;s own price. Re-running for the same dates now corrects any open date that has no booking.</span></label>' +
      '<label>Tuesday price (optional)<input id="bkGenTue" type="number" placeholder="25000"></label>' +
      '<label>Label<input id="bkGenLabel" value="Morning issue"></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkGenSlots()">Generate</button>' +
    '<div id="bkSlotList" style="margin-top:14px"></div>' +
    '<div id="bkSlotInv" style="margin-top:18px"></div></div>';
}

// ── OPEN DATES: list + capacity (2026-12-02) ─────────────────────────────────────────
// PATCH /api/booking/slots/:id (price, capacity, label, status) had no control AND no way to reach
// it: nothing in the console ever showed a slot id. Generating dates was possible, curating them
// was not — a date could not be closed when a sponsor pulled out, and capacity was fixed at
// generation. The list reads the same availability the booking page reads, so a row is a date the
// public can actually buy.
async function bkLoadSlotInventory() {
  var el = document.getElementById('bkSlotInv');
  if (!el || !BK.current) return;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading open dates…</div>';
  var today = new Date().toISOString().slice(0, 10);
  // The API refuses a window wider than 92 days (src/booking/service.rs MAX_RANGE_DAYS); asking for
  // 180 made this whole list answer 422 and the Edit control never render. 90 stays inside the cap.
  var later = new Date(Date.now() + 90 * 864e5).toISOString().slice(0, 10);
  var rows = [];
  try {
    rows = await bkCall('GET', '/calendars/' + BK.current + '/availability?from=' + today + '&to=' + later);
  } catch (e) {
    el.innerHTML = '<p class="muted">Could not read the open dates — ' + escapeHtml((e && e.message) || e) + '</p>';
    return;
  }
  if (!Array.isArray(rows)) rows = [];
  if (!rows.length) {
    el.innerHTML = '<h4 style="margin:0 0 6px">Open dates</h4><p class="muted">Nothing open yet — generate dates above.</p>';
    return;
  }
  var body = rows.map(function (r) {
    return '<tr><td>' + escapeHtml(new Date(r.starts_at).toLocaleDateString()) + '</td>' +
      '<td>' + escapeHtml(r.label || '') + '</td>' +
      '<td>' + escapeHtml(r.resource_name || '') + '</td>' +
      '<td>' + bkMoney(r.price_cents) + '</td>' +
      '<td>' + escapeHtml(String(r.remaining == null ? '' : r.remaining)) + '</td>' +
      '<td style="text-align:right">' + (r.slot_id
        ? '<button class="btn btn-secondary btn-xs" data-bkslot-edit="' + escapeHtmlAttr(String(r.slot_id)) + '" data-bkslot-label="' + escapeHtmlAttr(r.label || '') + '" data-bkslot-price="' + (r.price_cents || 0) + '">Edit</button>'
        : '<span class="muted">—</span>') + '</td></tr>';
  }).join('');
  el.innerHTML = '<h4 style="margin:0 0 6px">Open dates (' + rows.length + ')</h4>' +
    '<p class="muted" style="margin:0 0 8px;font-size:12px">Change a date&rsquo;s price or how many can be sold, or close it if it is no longer available.</p>' +
    '<div style="overflow:auto"><table class="table"><thead><tr><th>Date</th><th>Label</th><th>Position</th><th>Price</th><th>Open</th><th></th></tr></thead><tbody>' + body + '</tbody></table></div>';
}

function bkGenToggleAll(on) {
  Array.prototype.forEach.call(document.querySelectorAll('.bk-gen-res'), function (el) { el.checked = !!on; });
}

async function bkGenSlots() {
  const res = (BK.detail && BK.detail.resources) || [];
  if (!res.length) { bkFlash('Add a bookable item first.', false); return; }
  const picked = Array.prototype.filter.call(
    document.querySelectorAll('.bk-gen-res'), function (el) { return el.checked; }
  ).map(function (el) { return el.value; });
  if (!picked.length) { bkFlash('Tick at least one position.', false); return; }
  const days = (document.getElementById('bkGenDays').value || '').split(',')
    .map(function (d) { return parseInt(d.trim(), 10); }).filter(function (d) { return d >= 0 && d <= 6; });
  const body = {
    from: document.getElementById('bkGenFrom').value,
    to: document.getElementById('bkGenTo').value,
    weekdays: days,
    time: (document.getElementById('bkGenTime').value || '07:00') + ':00',
    price_cents: (function () {
      var raw = String((document.getElementById('bkGenPrice') || {}).value || '').trim();
      if (!raw) return null;                    // no override: the position's price is used
      var n = parseInt(raw, 10);
      return (!n || n <= 0) ? null : n;         // zero is not a price
    })(),
    label: document.getElementById('bkGenLabel').value || ''
  };
  const tue = parseInt(document.getElementById('bkGenTue').value, 10);
  if (!isNaN(tue)) body.weekday_prices = { '1': tue };
  try {
    // One call fills every ticked position and returns a per-position report, so the operator sees
    // what happened without loading the public page and counting tiles.
    const report = await bkCall(
      'POST',
      '/calendars/' + encodeURIComponent(BK.current) + '/slots/generate',
      Object.assign({}, body, { resource_ids: picked.length === res.length ? [] : picked })
    );
    const box = document.getElementById('bkSlotList');
    const rows = (report || []).map(function (r) {
      if (r.error) {
        return '<li><strong>' + escapeHtml(r.resource) + '</strong> — refused: ' + escapeHtml(r.error) + '</li>';
      }
      return '<li><strong>' + escapeHtml(r.resource) + '</strong> — ' +
        (r.created || 0) + ' date(s) added, ' + (r.corrected || 0) + ' corrected · ' +
        (r.open_slots || 0) + ' open now' +
        (r.prices ? ' at $' + escapeHtml(r.prices) : '') + '</li>';
    }).join('');
    const total = (report || []).reduce(function (n, r) { return n + (r.created || 0); }, 0);
    bkFlash('Generated ' + total + ' date(s).');
    if (box) box.innerHTML = '<h4>What this run produced</h4><ul>' + rows + '</ul>';
    await bkOpenDetail(BK.current, true);
    bkRender();
    if (box) box.innerHTML = '<h4>What this run produced</h4><ul>' + rows + '</ul>';
  } catch (e) { bkFlash(e.message, false); }
}

async function bkEditSlotPrices() { bkFlash('Edit a slot from its row in the availability list.'); }

/* ---- bundles ----------------------------------------------------------------------------------- */
function bkBundlePanel(bundles) {
  const rows = (bundles || []).map(function (b) {
    const what = b.kind === 'percent_off'
      ? b.percent_off + '% off ' + b.min_items + ' or more'
      : b.min_items + ' for ' + bkMoney(b.fixed_price_cents);
    return '<tr><td>' + escapeHtml(b.name) + '</td><td>' + what + '</td><td>' + (b.active ? 'On' : 'Off') + '</td></tr>';
  }).join('');
  return '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Bulk pricing</h3>' +
    '<p class="muted" style="margin-top:-6px">The best one that applies is used automatically — they never stack.</p>' +
    (bundles && bundles.length ? '<table class="table"><thead><tr><th>Name</th><th>Rule</th><th></th></tr></thead><tbody>' + rows + '</tbody></table>' : '') +
    '<div class="bk-form" style="margin-top:12px">' +
      '<label>Name<input id="bkBunName" placeholder="Any 4 issues for $700"></label>' +
      '<label>Type<select id="bkBunKind"><option value="fixed_price">A fixed total</option><option value="percent_off">A percentage off</option></select></label>' +
      '<label>At least<input id="bkBunMin" type="number" value="4" min="2"></label>' +
      '<label>Fixed total (cents)<input id="bkBunFixed" type="number" value="70000"></label>' +
      '<label>Percent off<input id="bkBunPct" type="number" value="10" min="1" max="100"></label>' +
    '</div>' +
    '<button class="btn btn-primary" onclick="bkAddBundle()">Add rule</button></div>';
}

async function bkAddBundle() {
  const kind = document.getElementById('bkBunKind').value;
  const body = {
    name: (document.getElementById('bkBunName').value || 'Bulk price').trim(),
    kind: kind,
    min_items: parseInt(document.getElementById('bkBunMin').value, 10) || 2
  };
  if (kind === 'fixed_price') body.fixed_price_cents = parseInt(document.getElementById('bkBunFixed').value, 10) || 0;
  else body.percent_off = parseInt(document.getElementById('bkBunPct').value, 10) || 10;
  try {
    await bkCall('POST', '/calendars/' + BK.current + '/bundles', body);
    await bkOpenDetail(BK.current, true); bkRender(); bkFlash('Rule added.');
  } catch (e) { bkFlash(e.message, false); }
}

/* ---- orders ------------------------------------------------------------------------------------ */
// ── THE CONNECTED CALENDAR: mirror out, busy in (kanban t_49566d49) ───────────────────────────
// CoreSwift keeps the booking; a third-party calendar is a MIRROR. This panel says what the mirror
// is doing, which of this calendar's slots it is blocking, where bookings arrived from, and the one
// endpoint another app (MissedCall's light booking, a phone system) posts a booking to.
function bkMirrorPanel(cal) {
  return '<div class="card" style="margin-top:10px"><div class="card-body">' +
    '<strong>Connected calendar — bookings mirror out, busy time mirrors in</strong>' +
    '<p class="muted" style="margin:4px 0 10px;font-size:12px">CoreSwift holds the booking. A connected Google Calendar gets one event per booking, and its own busy time is taken out of what this calendar offers — so a slot you are busy in elsewhere is never sold twice.</p>' +
    '<div id="bkMirrorBox" class="muted">Loading…</div>' +
    '<div class="bk-flash" id="bkMirrorFlash"></div>' +
    '<div style="margin-top:12px;padding-top:10px;border-top:1px solid rgba(128,128,128,.18)">' +
      '<strong style="font-size:13px">Bookings from another app (the intake door)</strong>' +
      '<p class="muted" style="margin:4px 0 8px;font-size:12px">MissedCall, a phone system or any future app pushes the booking it captured here with this account&#39;s API key. It lands on this calendar and timeline, tagged with its source, and a retry with the same <code>external_ref</code> creates nothing twice.</p>' +
      '<pre id="bkMirrorCurl" style="white-space:pre-wrap;font-size:11.5px;background:rgba(128,128,128,.10);padding:10px;border-radius:8px;margin:0 0 8px">POST ' + escapeHtml(location.origin) + '/api/external/bookings\nAuthorization: Bearer &lt;your account API key&gt;\n{\n  "external_ref": "call-12345",\n  "source": "missed_call",\n  "calendar": "' + escapeHtml(cal.slug) + '",\n  "starts_at": "2026-12-10T15:00:00Z",\n  "customer": { "name": "Ada Lovelace", "email": "ada@example.com", "phone": "+1..." },\n  "notes": "Booked by phone"\n}</pre>' +
      '<button class="btn btn-secondary btn-sm" onclick="bkMirrorCopy()">Copy the request</button>' +
      '<span class="muted" style="font-size:12px;margin-left:8px">A key is minted under Settings &rarr; API keys.</span>' +
    '</div></div></div>';
}

async function bkMirrorCopy() {
  const el = document.getElementById('bkMirrorCurl');
  if (!el) return;
  try { await navigator.clipboard.writeText(el.innerText); toast('Copied', 'success'); }
  catch (e) { toast('Select the text and copy it', 'error'); }
}

async function bkLoadMirror(id) {
  const el = document.getElementById('bkMirrorBox');
  if (!el || !id) return;
  let m = null;
  try { m = await API.get('/booking/calendars/' + encodeURIComponent(id) + '/external-calendar'); }
  catch (e) {
    el.innerHTML = '<span style="color:#b45309">Could not read the connected calendar: ' + escapeHtml(e.message) + '</span>';
    return;
  }
  const sync = m.sync || {};
  const busy = m.busy || [];
  const sources = m.sources || [];
  const stamp = function (v) { return v ? new Date(v).toLocaleString() : 'never'; };
  const conn = m.connected
    ? '<span class="badge badge-success">connected</span>'
    : '<span class="badge badge-muted">not connected</span>' +
      '<div class="muted" style="font-size:12px;margin-top:4px">Connect Google Calendar on the Booking tab — until then bookings are still taken here, they are just not mirrored.</div>';
  const errs = [];
  if (sync.last_push_error) errs.push('Last push: ' + sync.last_push_error);
  if (sync.last_pull_error) errs.push('Last pull: ' + sync.last_pull_error);
  const busyRows = busy.map(function (b) {
    return '<tr><td>' + escapeHtml((b.starts_at || '').slice(0, 16).replace('T', ' ')) + '</td>' +
      '<td>' + escapeHtml((b.ends_at || '').slice(0, 16).replace('T', ' ')) + '</td>' +
      '<td>' + escapeHtml(b.summary || 'busy') + '</td></tr>';
  }).join('');
  const srcChips = sources.length
    ? sources.map(function (x) { return '<span class="badge">' + escapeHtml(x.label || x.source) + ': ' + x.count + '</span>'; }).join(' ')
    : '<span class="muted">no bookings yet</span>';
  el.innerHTML =
    '<div>' + conn +
      ' <button class="btn btn-secondary btn-sm" onclick="bkMirrorSync(\'' + escapeHtmlAttr(id) + '\', this)">Sync now</button></div>' +
    '<div class="muted" style="font-size:12.5px;margin-top:8px">Last push: ' + escapeHtml(stamp(sync.last_push_at)) +
      ' · Last pull: ' + escapeHtml(stamp(sync.last_pull_at)) +
      ' · busy events held: ' + (sync.external_event_count || 0) + '</div>' +
    (errs.length ? '<div style="color:#b45309;font-size:12.5px;margin-top:6px">' + errs.map(escapeHtml).join('<br>') + '</div>' : '') +
    '<div style="margin-top:10px"><strong style="font-size:13px">Where these bookings came from</strong><div style="margin-top:4px">' + srcChips + '</div></div>' +
    (busy.length
      ? '<div style="margin-top:10px"><strong style="font-size:13px">Blocked by your connected calendar (next 7 days)</strong>' +
        '<p class="muted" style="margin:2px 0 6px;font-size:12px">These slots are NOT offered on the booking page, because the calendar is busy with the event named here.</p>' +
        '<table class="table"><thead><tr><th>From</th><th>To</th><th>Event</th></tr></thead><tbody>' + busyRows + '</tbody></table></div>'
      : '<div class="muted" style="font-size:12.5px;margin-top:8px">No busy time from the connected calendar in the next 7 days.</div>');
}

async function bkMirrorSync(id, btn) {
  const flash = document.getElementById('bkMirrorFlash');
  if (btn) { btn.disabled = true; btn.textContent = 'Syncing…'; }
  try {
    const r = await API.post('/booking/calendars/' + encodeURIComponent(id) + '/external-calendar', {});
    const p = (r && r.push) || {}, q = (r && r.pull) || {};
    if (flash) {
      flash.style.color = r && r.ok ? '#059669' : '#b45309';
      flash.textContent = 'Pushed ' + ((p.created || 0) + (p.updated || 0) + (p.removed || 0)) +
        ' change(s)' + (p.failed ? ' (' + p.failed + ' failed)' : '') +
        ' · busy events read: ' + (q.busy || 0) + (q.cached ? ' (cached)' : '');
    }
    await bkLoadMirror(id);
  } catch (e) {
    if (flash) { flash.style.color = '#b45309'; flash.textContent = e.message; }
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Sync now'; }
  }
}

function bkOrdersPanel() {
  return '<div class="card" id="bkAdTrayCard" style="display:none"></div>' +
    '<div class="card"><h3 style="margin-top:0">Orders</h3>' +
    '<p class="muted" style="font-size:12px;margin:-4px 0 8px">The Ad column is where each sponsor\'s ad stands. ' +
    'We approve every ad before it runs, and when our team designs it the sponsor approves the design first. ' +
    'Reminders stop the moment an ad arrives.</p>' +
    '<div id="bkOrders"><div class="loading-wrap"><div class="spinner"></div> Loading orders…</div></div></div>';
}

async function bkLoadOrders() {
  const el = document.getElementById('bkOrders');
  if (!el) return;
  try {
    const res = await bkCall('GET', '/calendars/' + BK.current + '/orders');
    const rows = (res && res.orders) ? res.orders : (Array.isArray(res) ? res : []);
    bkLoadAdTray();
    if (!rows.length) { el.innerHTML = '<p class="muted">No orders yet.</p>'; return; }
    el.innerHTML = '<table class="table"><thead><tr><th>Client</th><th>CRM contact</th><th>Total</th><th>Booking</th><th>Payment</th><th>Ad</th><th>Source</th><th>Came from</th><th>When</th><th></th></tr></thead><tbody>' +
      rows.map(function (o) {
        const live = o.status === 'pending';
        // DID THIS ORDER MAKE A CONTACT? (David, 2026-11-26) A test booking on a reserved address is
        // deliberately not allowed to mint a customer, and that used to look exactly like a broken
        // capture. The API answers the question per order; the screen repeats its sentence.
        const cap = o.capture || {};
        const capCell = cap.captured
          ? '<span class="badge badge-success">created</span>'
          : '<span class="badge badge-muted" title="' + escapeHtml(cap.reason || '') + '">none</span>'
            + (cap.reason ? '<div class="muted" style="font-size:11px;max-width:230px">' + escapeHtml(cap.reason) + '</div>' : '');
        return '<tr><td>' + escapeHtml(o.customer_name || '') +
          '<div class="muted" style="font-size:12px">' + escapeHtml(o.customer_email || '') + '</div></td>' +
          '<td>' + capCell + '</td>' +
          
          '<td>' + bkMoney(o.total_cents) + '</td>' +
          '<td><span class="badge">' + escapeHtml(o.status) + '</span></td>' +
          // paid / unpaid, in plain words. Internal only: a sponsor is told "booked", never "purchased".
          '<td><span class="badge" style="' + (o.payment_status === 'paid' ? 'background:#065f46;color:#d1fae5' : o.payment_status === 'refunded' ? 'background:#7c2d12;color:#ffedd5' : '') + '">' +
            escapeHtml(o.payment_status || 'unpaid') + '</span></td>' +
          // CARD 19 — the ad's status and its controls (approve, design, sponsor approval,
          // what to do when nothing arrived by the deadline).
          bkAdCell(o) +
          // WHERE IT CAME FROM (kanban t_49566d49): the booking page, a missed call, an operator, or
          // a spoke through the API. Read off the booking rows, so it cannot disagree with the data.
          '<td>' + ((o.sources && o.sources.length)
            ? o.sources.map(function (x) { return '<span class="badge">' + escapeHtml(x.label || x.source) + '</span>'; }).join(' ')
            : '<span class="badge badge-muted">before source tracking</span>') + '</td>' +
          '<td class="muted" style="font-size:12px;max-width:180px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">' +
            (o.tracking_url ? '<a href="' + escapeHtml(o.tracking_url) + '" target="_blank" rel="noopener">' + escapeHtml(o.tracking_url) + '</a>' : '—') + '</td>' +
          '<td class="muted">' + escapeHtml((o.created_at || '').slice(0, 16).replace('T', ' ')) + '</td>' +
          '<td style="text-align:right">' +
            '<button class="btn btn-ghost btn-sm" data-bkord-open="' + escapeHtmlAttr(String(o.id)) + '">Open</button> ' +
            // A TEST ORDER CAN BE TAKEN OUT OF THE LIST (Giraudy CEO audit, 2026-11-26, ask 2). The API
            // answers whether THIS row proves it is a test row; the control appears only where it says
            // so, and the server refuses a real customer's order whatever the screen sends.
            ((o.test_row && o.test_row.deletable)
              ? '<button class="btn btn-secondary btn-sm" style="color:#b91c1c" title="' + escapeHtml(o.test_row.why || '') + '" onclick="bkRemoveTestOrder(\'' + o.id + '\',\'' + escapeHtmlAttr(o.customer_email || '') + '\')">Remove test order</button> '
              : '') +
            (live
            ? ((o.total_cents > 0 && o.payment_status !== 'paid')
                // MONEY ALREADY RECEIVED OUTSIDE THE APP (David, 2026-12-01): cash, a transfer, a cheque.
                // This records the payment AND confirms the booking in one action, so a paid booking is
                // never stuck in `held` waiting for a processor that was never used.
                ? '<button class="btn btn-primary btn-sm" onclick="bkMarkPaid(\'' + o.id + '\',' + (o.total_cents || 0) + ',' + (o.contact_id ? 'true' : 'false') + ')">Mark paid</button> '
                : '') +
              '<button class="btn btn-primary btn-sm" onclick="bkConfirmOrder(\'' + o.id + '\')">Confirm</button> ' +
              '<button class="btn btn-secondary btn-sm" onclick="bkCancelOrder(\'' + o.id + '\')">Cancel</button>'
            : '') + '</td></tr>';
      }).join('') + '</tbody></table>';
  } catch (e) { el.innerHTML = '<p class="muted">Could not load orders — ' + escapeHtml(e.message) + '</p>'; }
}

// Record money that arrived OUTSIDE the app. The acknowledgement is deliberate: this writes "paid" into
// the account's records, so the operator states that the money was actually received — and since
// kanban t_9d56667e that statement is made in the console's own dialog, in one step, instead of a
// confirm box followed by two prompt() boxes and two alerts (all of which a browser can block, which
// left the operator pressing a button that did nothing).
//
// A SALE MUST NAME A PERSON (kanban t_939b2e68). A paid booking becomes a purchase, a purchase must
// belong to a contact, and a sale with no contact is invisible in every lifetime figure. So when the
// booking names nobody this ASKS who it was, in the same step, and only then records the payment. The
// server refuses either way — this is the screen making the refusal preventable rather than surprising.
function bkMarkPaid(id, cents, hasContact) {
  const amount = '$' + ((cents || 0) / 100).toFixed(2);
  const needContact = hasContact === false;
  showModal('Record ' + amount + ' as paid',
    '<p class="config-desc">Only do this once the money has actually arrived (cash, bank transfer, cheque). This marks the booking paid and confirms it.</p>' +
    '<div class="form-group"><label for="bkPaidRef">Payment reference (optional)</label>' +
    '<input type="text" id="bkPaidRef" placeholder="Transfer reference, cheque number"></div>' +
    (needContact
      ? '<div class="form-group"><label for="bkPaidEmail">Whose sale is it? The contact\'s email address</label>' +
        '<input type="email" id="bkPaidEmail" placeholder="name@example.com">' +
        '<p class="config-desc" style="margin:6px 0 0">This booking names nobody, so the money would count toward nobody\'s lifetime value. The address must already belong to a contact on this account.</p></div>'
      : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="bkMarkPaidSave(\'' + escapeHtmlAttr(String(id)) + '\',' + (cents || 0) + ',' + (needContact ? 'true' : 'false') + ')">Record payment</button>');
  const el = document.getElementById(needContact ? 'bkPaidEmail' : 'bkPaidRef');
  if (el) el.focus();
}

async function bkMarkPaidSave(id, cents, needContact) {
  const refEl = document.getElementById('bkPaidRef');
  const ref = ((refEl && refEl.value) || '').trim();
  let contactId = null;
  if (needContact) {
    const emailEl = document.getElementById('bkPaidEmail');
    const wanted = ((emailEl && emailEl.value) || '').trim();
    if (!wanted) {
      toast('Nothing was recorded. This booking names nobody, so it cannot be marked paid yet — attach the client to the booking (or add them as a contact), then mark it paid.', 'error');
      if (emailEl) emailEl.focus();
      return;
    }
    try {
      const found = await API.get('/contacts?search=' + encodeURIComponent(wanted) + '&limit=25');
      const list = (found && (found.contacts || found.items)) || (Array.isArray(found) ? found : []);
      // EXACT address only: the search is fuzzy, and attaching the sale to a lookalike address would
      // corrupt two customers' numbers at once. Anything else is left for the operator to add properly.
      const hit = list.find(function (c) { return (c.email || '').trim().toLowerCase() === wanted.toLowerCase(); });
      if (!hit) {
        toast('No contact on this account has the address ' + wanted + '. Add them on the Contacts screen first, then mark this booking paid — the sale has to name the person it belongs to.', 'error');
        if (emailEl) emailEl.focus();
        return;
      }
      contactId = hit.id;
    } catch (e) {
      toast('Could not look that contact up: ' + ((e && e.message) || e), 'error');
      return;
    }
  }
  try {
    await bkCall('POST', '/orders/' + id + '/mark-paid', { reference: ref || null, contact_id: contactId });
    closeModal();
    bkLoadOrders();
    bkFlash('Payment recorded — the booking is paid and confirmed.');
  } catch (e) {
    toast('Could not record the payment: ' + ((e && e.message) || e), 'error');
  }
}

async function bkConfirmOrder(id) {
  try { await bkCall('POST', '/orders/' + id + '/confirm', {}); bkLoadOrders(); bkFlash('Order confirmed.'); }
  catch (e) { bkFlash(e.message, false); }
}

function bkCancelOrder(id) {
  confirmThen('Cancel this booking? The slots go back into the calendar.', async function () {
    try { await bkCall('POST', '/orders/' + id + '/cancel', {}); bkLoadOrders(); bkFlash('Order cancelled — the slots are free again.'); }
    catch (e) { bkFlash(e.message, false); }
  });
}

// Remove a TEST order from the list. Only offered where the API says the row proves it is a test row
// (a reserved address, no CRM contact); the server re-derives that from the row and answers 409 for a
// real customer, so this confirmation is the operator's, not the guard.
async function bkRemoveTestOrder(id, email) {
  const ok = confirmThen('Remove the test order from ' + (email || 'this reserved address') + '?\n\n' +
    'This deletes the order and its positions. It is only offered for a booking whose buyer address is a ' +
    'reserved test identity that never became a client, and the removal is recorded in the audit log.');
  if (!ok) return;
  try {
    const r = await bkCall('DELETE', '/orders/' + id);
    await bkLoadOrders();
    bkFlash('Test order removed (' + ((r && r.bookings_removed) || 0) + ' position(s)) — recorded in the audit log.');
  } catch (e) { bkFlash(e.message, false); }
}


// ── CARD 19 — THE AD AFTER THE INSTRUCTIONS ─────────────────────────────────────────────────────
// What each sponsor's ad is doing (Waiting for ad, Received, Being designed, Waiting for sponsor
// approval, Sponsor approved, Approved, Published), both approvals, and the "Needs sorting" tray for
// sponsor emails that matched no booking. Every control here changes real behaviour on the server;
// the guide line is the paragraph above the orders table and the one in the tray.

function bkAdCell(o) {
  const ad = o && o.ad;
  if (!ad || !ad.needs_ad) return '<span class="muted">—</span>';
  const good = ad.status === 'approved' || ad.status === 'published';
  const warn = ad.missing && ad.status === 'waiting_for_ad';
  const badge = '<span class="badge' + (good ? ' badge-success' : '') + '"'
    + (warn ? ' style="background:#78350f;color:#fde68a"' : '') + '>'
    + escapeHtml(ad.label || ad.status || '') + '</span>'
    + (ad.use_basic_details ? ' <span class="muted" style="font-size:11px">on the basic details</span>' : '');
  const note = warn
    ? '<div class="muted" style="font-size:11px;color:#b45309">No ad by the deadline — choose what to do</div>'
    : '';
  const num = (String(o.id || '')).replace(/-/g, '').slice(0, 8).toUpperCase();
  const label = String(ad.label || ad.status || '').replace(/'/g, '');
  return badge + note + '<div style="margin-top:4px"><button class="btn btn-ghost btn-xs" '
    + 'onclick="bkAdOpen(\'' + escapeHtmlAttr(String(o.id)) + '\',\'' + escapeHtmlAttr(String(o.customer_name || '').replace(/'/g, '')) + '\',\'' + escapeHtmlAttr(num) + '\',\'' + escapeHtmlAttr(String(ad.status || '')) + '\',' + (ad.missing ? 'true' : 'false') + ',\'' + escapeHtmlAttr(label) + '\')">Ad controls</button></div>';
}

function bkAdLabelText(s) {
  const map = {
    waiting_for_ad: 'Waiting for ad',
    received: 'Received',
    design_needed: 'Being designed',
    being_designed: 'Being designed',
    waiting_for_approval: 'Waiting for sponsor approval',
    sponsor_approved: 'Sponsor approved — needs our approval',
    approved: 'Approved',
    published: 'Published',
    declined: 'Sent back to sponsor'
  };
  return map[s] || s || 'No ad needed';
}

function bkAdOpen(orderId, name, number, status, missing, label) {
  let html = '<p class="config-desc">Booking ' + escapeHtml(number || '') + ' — ' + escapeHtml(name || '') + '.</p>'
    + '<p style="font-size:13px"><strong>Now:</strong> ' + escapeHtml(label || bkAdLabelText(status)) + '</p>'
    + '<p class="config-desc">We approve every ad before it runs. When our team designs the ad, the sponsor approves the design first. Nothing runs by itself.</p>';
  if (status === 'waiting_for_ad' || missing) {
    html += '<div class="form-group"><label>No ad has arrived by the deadline — what should happen?</label>'
      + '<button class="btn btn-primary btn-sm" onclick="bkAdMissing(\'' + escapeHtmlAttr(orderId) + '\',\'basic_details\')">Run it on the basic details</button> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdMissing(\'' + escapeHtmlAttr(orderId) + '\',\'next_date\')">Move to the next open date</button> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdMissing(\'' + escapeHtmlAttr(orderId) + '\',\'refund_release\')">Refund and open the slot again</button> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdMissing(\'' + escapeHtmlAttr(orderId) + '\',\'refund_hold\')">Refund and keep the slot held</button>'
      + '<div class="muted" style="font-size:12px;margin-top:4px">Basic details means the business name, their web link and the words they sent.</div></div>';
  }
  if (status !== 'approved' && status !== 'published') {
    html += '<div class="form-group"><label>Our team is making the ad</label>'
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdDo(\'' + escapeHtmlAttr(orderId) + '\',\'being_designed\')">Mark as being designed</button> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdDo(\'' + escapeHtmlAttr(orderId) + '\',\'send_to_sponsor\')">Send the design to the sponsor to approve</button>'
      + '<div class="muted" style="font-size:12px;margin-top:4px">Sending it emails the sponsor their private page, where they press Approve or ask for a change.</div></div>'
      + '<div class="form-group"><label>Add the design our team made (image, PDF or text)</label>'
      + '<input type="file" id="bkAdDesignFile" accept="image/png,image/jpeg,image/webp,application/pdf,text/plain"> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdDesignUpload(\'' + escapeHtmlAttr(orderId) + '\')">Upload design</button></div>';
  }
  if (status === 'received' || status === 'sponsor_approved') {
    html += '<div class="form-group"><label>Our approval</label>'
      + '<button class="btn btn-primary btn-sm" onclick="bkAdDo(\'' + escapeHtmlAttr(orderId) + '\',\'approve\')">Approve this ad</button>'
      + '<div class="muted" style="font-size:12px;margin-top:4px">Approving lets the ad run in the issue; it does not publish it by itself.</div></div>';
  }
  if (status === 'approved') {
    html += '<div class="form-group"><label>It ran</label>'
      + '<button class="btn btn-primary btn-sm" onclick="bkAdDo(\'' + escapeHtmlAttr(orderId) + '\',\'published\')">Mark as published</button></div>';
  }
  if (status !== 'approved' && status !== 'published') {
    html += '<div class="form-group"><label>Send it back to the sponsor</label>'
      + '<input type="text" id="bkAdDeclineNote" placeholder="What should they change?"> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdDecline(\'' + escapeHtmlAttr(orderId) + '\')">Send back</button>'
      + '<div class="muted" style="font-size:12px;margin-top:4px">The note is emailed to the sponsor with their upload link.</div></div>';
  }
  showModal('Ad for booking ' + escapeHtml(number || ''), html, '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
}

async function bkAdDo(orderId, action, note) {
  try {
    const r = await bkCall('POST', '/orders/' + orderId + '/ad/action', { action: action, note: note || '' });
    closeModal();
    await bkLoadOrders();
    bkFlash('Ad is now: ' + (r.label || r.status) + (r.emailed ? ' — the sponsor was emailed.' : ''));
  } catch (e) { toast(e.message || String(e), 'error'); }
}

function bkAdDecline(orderId) {
  const el = document.getElementById('bkAdDeclineNote');
  bkAdDo(orderId, 'decline', (el && el.value) || '');
}

async function bkAdMissing(orderId, choice) {
  const body = choice === 'refund_release' ? { choice: 'refund', release_spot: true }
    : choice === 'refund_hold' ? { choice: 'refund', release_spot: false }
    : { choice: choice };
  try {
    const r = await bkCall('POST', '/orders/' + orderId + '/ad/missing-choice', body);
    closeModal();
    await bkLoadOrders();
    bkFlash(r.label || ('Choice saved: ' + (r.choice || choice)));
  } catch (e) { toast(e.message || String(e), 'error'); }
}

async function bkAdDesignUpload(orderId) {
  const inp = document.getElementById('bkAdDesignFile');
  const file = inp && inp.files && inp.files[0];
  if (!file) { toast('Choose the design file first', 'error'); return; }
  const fd = new FormData();
  fd.append('file', file);
  try {
    const headers = STATE.token ? { Authorization: 'Bearer ' + STATE.token } : {};
    const res = await fetch('/api/booking/orders/' + encodeURIComponent(orderId) + '/ad/design', { method: 'POST', headers: headers, body: fd });
    let d = null;
    try { d = await res.json(); } catch (_) {}
    if (!res.ok) throw new Error((d && (d.error || d.message)) || ('Upload failed (' + res.status + ')'));
    closeModal();
    await bkLoadOrders();
    bkFlash('Design file added — send it to the sponsor to approve when you are ready.');
  } catch (e) { toast(e.message || String(e), 'error'); }
}

async function bkLoadAdTray() {
  const cardEl = document.getElementById('bkAdTrayCard');
  if (!cardEl || !BK.current) return;
  let d = null;
  try { d = await bkCall('GET', '/calendars/' + BK.current + '/ad-replies'); }
  catch (e) { cardEl.style.display = 'none'; return; }
  const list = (d && d.needs_sorting) || [];
  const inbox = (d && d.inbound_address) || '';
  const orders = (d && d.orders) || [];
  let html = '<h3 style="margin-top:0">Ads — Needs sorting (' + list.length + ')</h3>'
    + '<p class="config-desc">Sponsor replies arrive by email. Each one is matched by the email thread first, then the booking number, then the sender — and when none of those names exactly one booking it waits here until you say which booking it belongs to. Never guessed.</p>'
    + (inbox ? '<p class="config-desc">This calendar&rsquo;s reply address (give it to your mail provider so replies reach us): <code>' + escapeHtml(inbox) + '</code></p>' : '');
  if (!list.length) html += '<p class="muted" style="margin:4px 0 0">Nothing waiting.</p>';
  list.forEach(function (r) {
    const opts = orders.map(function (o) {
      return '<option value="' + escapeHtmlAttr(o.order_id) + '">' + escapeHtml((o.booking_number || '') + ' — ' + (o.customer_name || '') + ' (' + (o.ad_label || '') + ')') + '</option>';
    }).join('');
    const files = (r.files || []).map(function (f) { return escapeHtml(f.filename); }).join(', ') || 'none';
    html += '<div style="border-top:1px solid var(--border,#e5e7eb);padding:8px 0">'
      + '<div><strong>' + escapeHtml(r.from_email || '') + '</strong> — ' + escapeHtml(r.subject || '(no subject)') + '</div>'
      + '<div class="muted" style="font-size:12px">' + escapeHtml(String(r.received_at || '').slice(0, 16).replace('T', ' ')) + ' · files: ' + files + '</div>'
      + (r.body_excerpt ? '<div class="muted" style="font-size:12px;max-width:640px">' + escapeHtml(r.body_excerpt) + '</div>' : '')
      + '<div style="margin-top:6px"><select id="bkAdAssign_' + escapeHtmlAttr(r.reply_id) + '" class="form-input" style="max-width:380px">'
      + (opts || '<option value="">no bookings on this calendar</option>') + '</select> '
      + '<button class="btn btn-primary btn-sm" onclick="bkAdAssign(\'' + escapeHtmlAttr(r.reply_id) + '\')">Put on this booking</button> '
      + '<button class="btn btn-secondary btn-sm" onclick="bkAdDismiss(\'' + escapeHtmlAttr(r.reply_id) + '\')">Not an ad — dismiss</button></div></div>';
  });
  cardEl.innerHTML = html;
  cardEl.style.display = 'block';
}

async function bkAdAssign(replyId) {
  const sel = document.getElementById('bkAdAssign_' + replyId);
  const orderId = sel && sel.value;
  if (!orderId) { toast('Pick the booking first', 'error'); return; }
  try {
    const r = await bkCall('POST', '/ad-replies/' + encodeURIComponent(replyId) + '/assign', { order_id: orderId });
    await bkLoadOrders();
    bkFlash('Reply placed on booking ' + (r.booking_number || '') + ' — the ad is now Received.');
  } catch (e) { toast(e.message || String(e), 'error'); }
}

async function bkAdDismiss(replyId) {
  try {
    await bkCall('POST', '/ad-replies/' + encodeURIComponent(replyId) + '/dismiss', {});
    await bkLoadOrders();
    bkFlash('Reply dismissed.');
  } catch (e) { toast(e.message || String(e), 'error'); }
}

TAB_RENDERERS['booking'] = () => pageHeader(
  'Booking',
  'One engine, three kinds of calendar — appointment times, dated slots for sale, or a date range',
  '<button class="btn btn-secondary btn-sm" onclick="bkInit()">↻ Reload</button>'
) + '<div id="bkWrap"><div class="loading-wrap"><div class="spinner"></div> Loading calendars…</div></div>'
  // Retired from the old Calendar screen: the public address of this account and the Google
  // Calendar each booking calendar mirrors into. Both belong here, where calendars are managed.
  + '<div id="calHost"><div class="loading-wrap"><div class="spinner"></div> Loading your booking address...</div></div>'
  + '<div id="gcContent"></div><div id="gcFlow"></div>';

TAB_LOADERS['booking'] = async () => {
  await bkInit();
  await bkLoadHost();
  bkRender();
  if (BK.current) { await bkLoadNotify(); await bkLoadOrders(); }
  // the address card and the Google mirroring list, moved off the retired Calendar screen
  await loadCalendarTab();
};