/* CoreSwift console module: monitoring
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// Every value this module puts into innerHTML goes through esc(): the delivery list carries the
// provider's own error text and the destination address, both free text from the API. The console's
// other escapers live in a sibling file's scope, so this module carries its own. Without it the whole
// Monitoring tab threw `esc is not defined` on render (measured 2026-12-07 on the admin console).
function esc(s) {
  var d = document.createElement('div');
  d.textContent = String(s == null ? '' : s);
  return d.innerHTML;
}

// Same reason as esc(): the delivery-failures table prints a timestamp and this module owns
// the formatters it calls, because a sibling file's scope is not shared. Without this the
// panel caught ReferenceError: fmtDate is not defined and showed that sentence instead of
// the failed delivery (measured live on the admin console, 2026-12-07).
function fmtDate(v) {
  if (!v) return '\u2014';
  var d = new Date(v);
  if (isNaN(d.getTime())) return String(v);
  return d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' }) +
         ' ' + d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
}

// ---------------------------------------------------------------- MONITORING
function monitoringShell() {
  return pageHeader('Monitoring', 'Account health signals and thresholds',
    '<button class="btn btn-primary btn-sm" onclick="monNewThreshold()">+ New Threshold</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="monRefresh()">↻ Refresh</button>') +
  '<div id="monHealthWrap"></div>' +
  // DELIVERY FAILURES (ARCHITECTURE.md v1 decision 3). A message that ran out of attempts is not "handled"
  // because the row says dead: it has to be visible to the person who can do something about it. This panel
  // is the console half of /api/outbox — without it the outbox would be a table nobody ever looks at.
  '<div id="dlvWrap" class="card" style="margin-top:16px"><h3 style="margin-top:0">Delivery failures</h3>' +
  '<div class="config-desc" style="margin:0 0 10px">Every message this account sends leaves a job. A job that ' +
  'runs out of retries stops here instead of disappearing — the retry ladder is 1 minute, 5 minutes, 30 minutes, ' +
  '2 hours, then 6 hours. <strong>Retry now</strong> puts a failed delivery back at the start of that ladder. ' +
  'Nothing to set up: this panel is empty when nothing has failed. ' +
  '<a href="#" onclick="showModal(\'Delivery failures\', \'<p class=&quot;config-desc&quot;>A delivery job is recorded the moment a message ' +
  'is queued, so a provider outage, a wrong credential or a crash cannot lose it. Each attempt moves the job along ' +
  'the ladder; after the fifth failure it is marked dead and listed here with the provider\'s own error. If the ' +
  'cause was a bad address or a provider problem, fix it and press Retry now — the job re-queues from the first ' +
  'step, not from where it stopped. A job that already succeeded cannot be retried.</p>\'); return false;">How this works</a>' +
  '</div>' +
  '<div id="dlvBody"><div class="loading-wrap"><div class="spinner"></div> Checking deliveries...</div></div></div>' +
  // FAILED EMAIL SENDS (2026-12-10). The outbox above covers delivery JOBS (webhooks). Email leaves on a
  // second lane, written by the mailer into `outbound_messages`, and its failures had no screen at all:
  // a campaign or automation that could not send was recorded and then never spoken about. This panel is
  // the email half — every failed send with the mailer's own reason and a Retry that re-queues it.
  '<div id="mailFailWrap" class="card" style="margin-top:16px"><h3 style="margin-top:0">Failed email sends</h3>' +
  '<div class="config-desc" style="margin:0 0 10px">Emails this account sent that did not go out, newest first, ' +
  'with the reason the mail provider gave. <strong>Retry now</strong> puts a failed email back at the start of ' +
  'the retry ladder. An address that can never receive mail (a misspelling, or an address on this app\'s own ' +
  'sending domain) is not re-queued — the panel says so and marks it withheld instead of failed. ' +
  'A send interrupted mid-flight (for example by a restart) is put back in the queue and counted ' +
  'as an attempt, so a message is never left silently undelivered. ' +
  'This list is empty when everything has been going out. ' +
  '<a href="#" onclick="showModal(\'Failed email sends\', \'<p class=&quot;config-desc&quot;>Every email this account sends is ' +
  'written down before the provider is called, so a refusal or an outage cannot lose it, and a send ' +
  'cut off mid-flight is recovered and retried. A send that fails keeps ' +
  'the provider sentence here. Pressing Retry now resets its attempts and the mailer tries again on its own ' +
  'schedule. If the reason names the address, correct the contact and send a new message instead — retrying a ' +
  'broken address only produces the same failure.</p>\'); return false;">How this works</a>' +
  '</div>' +
  '<div id="mailFailBody"><div class="loading-wrap"><div class="spinner"></div> Checking email sends...</div></div></div></div>' +
  // The If-Not-Then follow-up queue. This slot existed only inside automation.js (which renders
  // into #ruleScheduled and returns silently when the element is absent), so its card was written,
  // shipped and never SHOWN: nothing on any tab rendered the container. Measured 2026-12-11 while
  // proving the failed-follow-up state — the panel answered state=failed on the API and the screen
  // never drew it. The queue belongs here, beside the failed-send list, because both answer "what
  // did this account promise and not do?".
  '<div id="ruleScheduled" style="margin-top:16px"></div>' +
  '<div id="monContent"><div class="loading-wrap"><div class="spinner"></div> Loading monitoring...</div></div>';
}
async function loadMonitoringTab() {
  const el = document.getElementById('monContent');
  if (!el) return;
  try {
    const health = await API.get('/monitoring/health');
    const thresholds = famList(await API.get('/monitoring/thresholds'), 'thresholds');
    const profiles = famList(await API.get('/monitoring/account-health/profiles'), 'profiles');
    let h = '<div class="stats-grid">' +
      '<div class="stat-card accent"><div class="stat-icon">🧠</div><div class="stat-value">' + (health.score !== undefined ? health.score : '—') + '</div><div class="stat-label">Health score</div></div>' +
      '<div class="stat-card"><div class="stat-icon">🚦</div><div class="stat-value">' + fh(health.risk_level) + '</div><div class="stat-label">Risk level</div></div>' +
      '</div>' +
      card('Signal status', '<p style="color:var(--text-secondary);margin:0">' + fh(health.message) + '</p>', '');
    h += '<br>' + card('Health thresholds',
      dataTable(['Name', 'Metric', 'Operator', 'Value', 'Risk', 'Actions'],
        thresholds.map(function (t) {
          return [fh(t.name), fh(t.metric), fh(t.operator), t.value, fh(t.risk_level),
            '<button class="btn btn-ghost btn-xs" onclick="monDeleteThreshold(\'' + t.id + '\')">Delete</button>'];
        }), 'No thresholds configured.'), '');
    // The account-health card. The workspace's profiles come from the app itself now (t_d075e1d8):
    // the screen used to ask the operator to paste a profile id copied from the database, which is not
    // something a customer can do. With no profiles the card says so in plain words instead of
    // offering controls that can only fail.
    const profileOptions = profiles.map(function (p) {
      const state = p.current_state ? ' — ' + String(p.current_state).replace(/_/g, ' ') : '';
      return '<option value="' + escapeHtml(p.id) + '">' + escapeHtml(p.label) + escapeHtml(state) + '</option>';
    }).join('');
    h += '<br>' + card('Account-health signal', profiles.length ?
      ('<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div><label for="monProfile" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Business profile</label>' +
        '<select id="monProfile" style="padding:8px;min-width:300px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
        profileOptions + '</select></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="monCheckProfile()">Load status</button>' +
      '</div>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap;margin-top:12px">' +
        '<div><label for="monMilestone" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Record milestone</label>' +
        '<select id="monMilestone" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          '<option value="first_contact">First contact</option><option value="first_pipeline">First pipeline</option>' +
          '<option value="first_campaign">First campaign</option><option value="first_automation">First automation</option></select></div>' +
        '<button class="btn btn-primary btn-sm" onclick="monRecordMilestone()">Record</button>' +
      '</div>' +
      '<p class="config-hint">Pick a profile to see its health, then record a milestone against it. ' +
      'A milestone is added to the profile\'s activity and lifts its health score.</p>' +
      '<div id="monProfileOut" style="margin-top:12px"></div>')
      :
      ('<p style="color:var(--text-secondary);margin:0">No business profiles in this workspace yet. ' +
       'A profile shows up here as soon as one is created for this workspace.</p>'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Monitoring', e); }
}
function monNewThreshold() {
  showModal('New Health Threshold',
    '<div class="form-group"><label>Name</label><input type="text" id="mhName" placeholder="No login in 14 days"></div>' +
    '<div class="form-group"><label>Entity type</label><select id="mhEntity">' +
      '<option value="contact">Contact</option><option value="company">Company</option><option value="tenant">Tenant</option></select></div>' +
    '<div class="form-group"><label>Metric</label><input type="text" id="mhMetric" placeholder="days_inactive"></div>' +
    '<div class="form-group"><label>Operator</label><select id="mhOp">' +
      '<option value="gt">&gt;</option><option value="gte">&gt;=</option><option value="lt">&lt;</option>' +
      '<option value="lte">&lt;=</option><option value="eq">=</option></select></div>' +
    '<div class="form-group"><label>Value</label><input type="number" id="mhValue" value="14"></div>' +
    '<div class="form-group"><label>Risk level</label><select id="mhRisk">' +
      '<option value="warning">Warning</option><option value="critical">Critical</option>' +
      '<option value="info">Info</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="monCreateThreshold()">Create</button>');
}
async function monCreateThreshold() {
  const name = (document.getElementById('mhName').value || '').trim();
  const metric = (document.getElementById('mhMetric').value || '').trim();
  if (!name || !metric) { toast('Name and metric are required', 'error'); return; }
  try {
    await API.post('/monitoring/thresholds', {
      name: name,
      entity_type: document.getElementById('mhEntity').value,
      metric: metric,
      operator: document.getElementById('mhOp').value,
      value: parseInt(document.getElementById('mhValue').value, 10) || 0,
      risk_level: document.getElementById('mhRisk').value
    });
    closeModal(); toast('Threshold created', 'success'); loadMonitoringTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function monDeleteThreshold(id) {
  confirmThen('Delete this health threshold? Nothing will alert on it afterwards.', function () {
    API.del('/monitoring/thresholds/' + id)
      .then(function () { toast('Threshold deleted', 'success'); loadMonitoringTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
async function monCheckProfile() {
  const pidEl = document.getElementById('monProfile');
  const pid = pidEl ? (pidEl.value || '').trim() : '';
  const out = document.getElementById('monProfileOut');
  if (!pid) { toast('Choose a business profile first', 'error'); return; }
  try {
    const s = await API.get('/monitoring/account-health/status/' + pid);
    out.innerHTML = '<pre style="white-space:pre-wrap;font-size:.78rem;color:var(--text-secondary)">' +
      escapeHtml(JSON.stringify(s, null, 2)) + '</pre>';
  } catch (e) { famErr(out, 'Account health status', e); }
}
async function monRecordMilestone() {
  const pidEl = document.getElementById('monProfile');
  const pid = pidEl ? (pidEl.value || '').trim() : '';
  if (!pid) { toast('Choose a business profile first', 'error'); return; }
  try {
    await API.post('/monitoring/account-health/milestone', {
      business_profile_id: pid, milestone_type: document.getElementById('monMilestone').value
    });
    toast('Milestone recorded', 'success'); monCheckProfile();
  } catch (e) { toast('Record failed: ' + e.message, 'error'); }
}

// ---------------------------------------------------------------- WIDGETS
function widgetsShell() {
  return pageHeader('Widgets', 'Support widgets and their inboxes',
    '<button class="btn btn-secondary btn-sm" onclick="wgNewInbox()">+ New Inbox</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="wgNewWidget()">+ New Widget</button>') +
  '<div id="wgContent"><div class="loading-wrap"><div class="spinner"></div> Loading widgets...</div></div>';
}
async function loadWidgetsTab() {
  const el = document.getElementById('wgContent');
  if (!el) return;
  try {
    const widgets = famList(await API.get('/widgets'), 'widgets');
    const inboxes = famList(await API.get('/widgets/inboxes'), 'inboxes');
    WGW.widgets = widgets; WGW.inboxes = inboxes;
    let h = card('Inboxes',
      '<p style="color:var(--text-secondary);margin:0 0 8px">A widget sends its tickets to one of these. Edit an inbox to rename it or change where it forwards.</p>' +
      dataTable(['Name', 'Forward address', 'Created', 'Actions'],
        inboxes.map(function (i) {
          return [fh(i.name), fh(i.email_fwd), i.created_at ? new Date(i.created_at).toLocaleDateString() : '—',
            '<button class="btn btn-ghost btn-xs" onclick="wgEditInbox(\'' + i.id + '\')">Edit</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="wgDeleteInbox(\'' + i.id + '\')">Delete</button>'];
        }), 'No inboxes yet — create one before adding a widget.'), '');
    h += '<br>' + card('Widgets',
      '<p style="color:var(--text-secondary);margin:0 0 8px">Edit a widget to rename it, change its greeting or colour, or switch it off without removing it from your site.</p>' +
      dataTable(['Name', 'Slug', 'Inbox', 'Position', 'Active', 'Actions'],
        widgets.map(function (w) {
          const inb = inboxes.find(function (i) { return i.id === w.inbox_id; });
          return [fh(w.name), fh(w.slug), inb ? fh(inb.name) : '—', fh(w.position),
            w.is_active ? '<span class="badge badge-success">yes</span>' : '<span class="badge badge-muted">no</span>',
            '<button class="btn btn-ghost btn-xs" onclick="wgShowEmbedFor(\'' + w.id + '\')">Get code</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="wgEditWidget(\'' + w.id + '\')">Edit</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="wgDeleteWidget(\'' + w.id + '\')">Delete</button>'];
        }), 'No widgets yet.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Widgets', e); }
}
// PATCH /api/widgets/:id and /api/widgets/inboxes/:id had no console caller in either twin: a widget
// could be created and deleted but never renamed, recoloured or switched off, and an inbox's forward
// address was fixed at creation. Both are reachable from the rows above.
var WGW = { widgets: [], inboxes: [] };
function wgAttr(v) { return fh(v).replace(/"/g, '&quot;'); }

function wgEditInbox(id) {
  const i = (WGW.inboxes || []).find(function (x) { return String(x.id) === String(id); });
  if (!i) { toast('That inbox is not on this screen any more — reload the tab', 'error'); return; }
  showModal('Edit the inbox "' + fh(i.name) + '"',
    '<div class="form-group"><label>Name</label><input type="text" id="wgEditInboxName" value="' + wgAttr(i.name) + '"></div>' +
    '<div class="form-group"><label>Forward address</label><input type="email" id="wgEditInboxFwd" value="' + wgAttr(i.email_fwd) + '" placeholder="support@yourdomain.com"></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">Tickets that land in this inbox are forwarded to this address, and its name is what the widget table shows.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wgSaveInbox(\'' + i.id + '\')">Save changes</button>');
}
async function wgSaveInbox(id) {
  const name = (document.getElementById('wgEditInboxName').value || '').trim();
  if (!name) { toast('Inbox name is required', 'error'); return; }
  try {
    await API.patch('/widgets/inboxes/' + encodeURIComponent(id), {
      name: name, email_fwd: (document.getElementById('wgEditInboxFwd').value || '').trim() || null
    });
    closeModal(); toast('Inbox updated', 'success'); loadWidgetsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
function wgEditWidget(id) {
  const w = (WGW.widgets || []).find(function (x) { return String(x.id) === String(id); });
  if (!w) { toast('That widget is not on this screen any more — reload the tab', 'error'); return; }
  const pos = ['bottom-right', 'bottom-left'];
  showModal('Edit the widget "' + fh(w.name) + '"',
    '<div class="form-group"><label>Name</label><input type="text" id="wgEditName" value="' + wgAttr(w.name) + '"></div>' +
    '<div class="form-group"><label>Theme colour</label><input type="text" id="wgEditColor" value="' + wgAttr(w.theme_color) + '"></div>' +
    '<div class="form-group"><label>Greeting</label><input type="text" id="wgEditGreeting" value="' + wgAttr(w.greeting) + '" placeholder="Hi! How can we help?"></div>' +
    '<div class="form-group"><label>Position</label><select id="wgEditPos">' +
      pos.map(function (p) { return '<option value="' + p + '"' + (p === w.position ? ' selected' : '') + '>' + p + '</option>'; }).join('') +
      '</select></div>' +
    '<div class="form-group"><label><input type="checkbox" id="wgEditOn" style="width:auto"' + (w.is_active ? ' checked' : '') + '> Shown on the sites where the embed snippet is pasted</label></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">Switching a widget off hides the bubble everywhere its snippet is pasted; the snippet and this row are kept, so switching it back on needs no re-install.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wgSaveWidget(\'' + w.id + '\')">Save changes</button>');
}
async function wgSaveWidget(id) {
  const name = (document.getElementById('wgEditName').value || '').trim();
  if (!name) { toast('Widget name is required', 'error'); return; }
  try {
    await API.patch('/widgets/' + encodeURIComponent(id), {
      name: name,
      theme_color: (document.getElementById('wgEditColor').value || '').trim() || null,
      greeting: (document.getElementById('wgEditGreeting').value || '').trim() || null,
      position: document.getElementById('wgEditPos').value,
      is_active: document.getElementById('wgEditOn').checked
    });
    closeModal(); toast('Widget updated', 'success'); loadWidgetsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
function wgNewInbox() {
  showModal('New Ticket Inbox',
    '<div class="form-group"><label>Name</label><input type="text" id="wgInboxName" placeholder="Support"></div>' +
    '<div class="form-group"><label>Forward address</label><input type="email" id="wgInboxFwd" placeholder="support@yourdomain.com"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wgCreateInbox()">Create</button>');
}
async function wgCreateInbox() {
  const name = (document.getElementById('wgInboxName').value || '').trim();
  if (!name) { toast('Inbox name is required', 'error'); return; }
  try {
    await API.post('/widgets/inboxes', {
      name: name, email_fwd: (document.getElementById('wgInboxFwd').value || '').trim() || null
    });
    closeModal(); toast('Inbox created', 'success'); loadWidgetsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function wgDeleteInbox(id) {
  confirmThen('Delete this inbox?', function () {
    API.del('/widgets/inboxes/' + id)
      .then(function () { toast('Inbox deleted', 'success'); loadWidgetsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
function wgNewWidget() {
  showModal('New Support Widget',
    '<div class="form-group"><label>Name</label><input type="text" id="wgName" placeholder="Website chat"></div>' +
    '<div class="form-group"><label>Theme colour</label><input type="text" id="wgColor" value="#6366f1"></div>' +
    '<div class="form-group"><label>Greeting</label><input type="text" id="wgGreeting" placeholder="Hi! How can we help?"></div>' +
    '<div class="form-group"><label>Position</label><select id="wgPos">' +
      '<option value="bottom-right">bottom-right</option><option value="bottom-left">bottom-left</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wgCreateWidget()">Create</button>');
}
async function wgCreateWidget() {
  const name = (document.getElementById('wgName').value || '').trim();
  if (!name) { toast('Widget name is required', 'error'); return; }
  let res = null;
  try {
    res = await API.post('/widgets', {
      name: name,
      theme_color: (document.getElementById('wgColor').value || '').trim() || null,
      greeting: (document.getElementById('wgGreeting').value || '').trim() || null,
      position: document.getElementById('wgPos').value
    });
    closeModal(); toast('Widget created', 'success'); await loadWidgetsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); return; }
  // The snippet is the whole point of making a widget, and it lives ONLY on the create response —
  // GET /widgets serves the row, which has no embed column. The tenant console used to discard it,
  // so a widget made here could never be installed. Shown at creation AND reachable later through
  // GET /widgets/<id>/embed ("Get code" on the row).
  if (res && res.embed_code) wgCodeModal(name, res.embed_code);
}

/** Show the install snippet with a Copy button. `code` is the ready-to-paste <script> tag. */
function wgCodeModal(name, code) {
  showModal('Embed code — ' + (name || 'widget'),
    '<p style="color:var(--text-secondary);margin:0 0 8px">Paste this where the widget should appear ' +
    'on your site (just before <code>&lt;/body&gt;</code>). It loads the bubble on every page it is on.</p>' +
    '<textarea readonly id="wgEmbedCode" rows="3" style="width:100%;font-family:monospace;font-size:.8rem">' +
    fh(code) + '</textarea>',
    '<button class="btn btn-ghost" onclick="wgCopyCode()">Copy</button>' +
    '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
}

function wgSelectCopy(el, done) {
  try { el.focus(); el.select(); document.execCommand('copy'); done(); }
  catch (e) { toast('Select the code and copy it', 'error'); }
}

function wgCopyCode() {
  const el = document.getElementById('wgEmbedCode');
  if (!el) return;
  const done = function () { toast('Embed code copied', 'success'); };
  // Clipboard API needs a secure context; the select+execCommand path is the fallback for anything
  // that refuses it. Both leave the textarea readable so the code can always be copied by hand.
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(el.value).then(done).catch(function () { wgSelectCopy(el, done); });
  } else { wgSelectCopy(el, done); }
}

/** "Get code" on an existing widget row — the route the create modal alone never left behind. */
async function wgShowEmbedFor(id) {
  const w = (WGW.widgets || []).find(function (x) { return String(x.id) === String(id); });
  try {
    const res = await API.get('/widgets/' + encodeURIComponent(id) + '/embed');
    if (!res || !res.embed_code) { toast('The server did not return an embed code', 'error'); return; }
    wgCodeModal(w ? w.name : '', res.embed_code);
  } catch (e) { toast('Could not load the embed code: ' + e.message, 'error'); }
}
function wgDeleteWidget(id) {
  confirmThen('Delete this widget?', function () {
    API.del('/widgets/' + id)
      .then(function () { toast('Widget deleted', 'success'); loadWidgetsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
async function monShowHealth() {
  const el = document.getElementById('monHealthWrap');
  if (!el) return;
  try {
    const h = await API.get('/admin/health');
    const ok = h && (h.status === 'healthy' || h.status === 'ok');
    el.innerHTML = '<div class="card" style="margin-bottom:16px"><div class="card-body" style="font-size:13px">' +
      '<span class="badge ' + (ok ? 'badge-success' : 'badge-danger') + '">' + escapeHtml((h && h.status) || 'unknown') + '</span>' +
      '<span style="color:var(--text-secondary);margin-left:8px">database ' + escapeHtml((h && h.database) || '?') +
      ' · service ' + escapeHtml((h && h.service) || '?') + '</span></div></div>';
  } catch (e) {
    el.innerHTML = '<div class="card" style="margin-bottom:16px"><div class="card-body" style="font-size:13px">' +
      '<span class="badge badge-danger">health check refused</span><span style="color:var(--text-secondary);margin-left:8px">' + escapeHtml(e.message || String(e)) + '</span></div></div>';
  }
}

TAB_RENDERERS['monitoring'] = monitoringShell;
// Refresh reloads every panel on the tab. It used to call loadMonitoringTab() alone, so the delivery
// panels kept whatever they rendered when the tab was first opened — a person pressing Refresh after
// fixing a credential saw the old failure sitting there.
function monRefresh() { loadMonitoringTab(); monShowHealth(); dlvLoad(); mailFailLoad(); if (typeof ruleLoadScheduled === 'function') ruleLoadScheduled(); }
TAB_RENDERERS['widgets'] = widgetsShell;
TAB_LOADERS['monitoring'] = function () { loadMonitoringTab(); monShowHealth(); dlvLoad(); mailFailLoad(); if (typeof ruleLoadScheduled === 'function') ruleLoadScheduled(); };
TAB_LOADERS['widgets'] = loadWidgetsTab;

function monCancelDelayed(id) {
  confirmThen('Cancel this scheduled follow-up?', function () {
    API.del('/events/delayed/' + encodeURIComponent(id))
      .then(function () { toast('Scheduled action cancelled', 'success'); ruleLoadScheduled(); })
      .catch(function (e) { toast('Could not cancel: ' + e.message, 'error'); });
  });
}

// ── Delivery failures panel (outbox console door) ─────────────────────────────────────────────────
// Reads GET /api/outbox (default status=dead, account-admin only) and offers a re-queue. Every empty
// state carries the server's own reason, so a green zero cannot be read as "nothing was ever sent".
async function dlvLoad() {
  const el = document.getElementById('dlvBody');
  if (!el) return;
  try {
    const d = await API.get('/outbox?status=dead&limit=25');
    const jobs = d.jobs || [];
    if (!jobs.length) {
      el.innerHTML = '<p class="muted">' + fh(d.empty_reason || 'Nothing has failed to deliver.') + '</p>';
      return;
    }
    el.innerHTML = '<p class="muted">' + jobs.length + ' delivery attempt(s) ran out of retries. ' +
      'Nothing was dropped silently — each one is here with its last error.</p>' +
      '<table class="table"><thead><tr><th>When</th><th>Type</th><th>To</th><th>Tries</th><th>Last error</th><th></th></tr></thead><tbody>' +
      jobs.map(function (j) {
        return '<tr><td>' + fh(fmtDate(j.created_at)) + '</td><td>' + fh(j.job_type) + '</td><td>' +
          fh(j.destination) + '</td><td>' + fh(j.attempt_count + '/' + j.max_attempts) + '</td><td>' +
          fh(j.last_error || '—') + '</td><td><button class="btn btn-secondary btn-sm" onclick="dlvRetry(\'' +
          j.id + '\')">Retry now</button></td></tr>';
      }).join('') + '</tbody></table>';
  } catch (e) {
    el.innerHTML = '<p class="muted">Could not read deliveries: ' + fh(e.message) + '</p>';
  }
}

function dlvRetry(id) {
  confirmThen('Queue this delivery again from the start?', function () {
    API.post('/outbox/' + encodeURIComponent(id) + '/retry', {})
      .then(function () { toast('Queued again', 'success'); dlvLoad(); })
      .catch(function (e) { toast('Could not retry: ' + e.message, 'error'); });
  });
}

// ── Failed email sends (2026-12-10) ───────────────────────────────────────────────────────────────
// Reads GET /api/comms/messages?channel=email&status=failed — the mailer's own record of sends that did
// not leave — and offers the re-queue the API already exposes (POST /comms/messages/:id/retry). The
// reason is shown in the provider's words: it is the sentence that tells a person whether the address is
// wrong or the account is. An empty list says so plainly instead of rendering a bare table.
async function mailFailLoad() {
  const el = document.getElementById('mailFailBody');
  if (!el) return;
  try {
    const d = await API.get('/comms/messages?channel=email&status=failed&per_page=25');
    const msgs = d.messages || [];
    if (!msgs.length) {
      el.innerHTML = '<p class="muted">No email has failed to send. When one does, it appears here with the ' +
        'reason, and you can retry it from this panel.</p>';
      return;
    }
    const s = d.summary || null;
    const failedTotal = s && typeof s.total === 'number' ? s.total : d.total;
    const permanent = s && typeof s.permanent === 'number' ? s.permanent : null;
    let line = failedTotal + ' email(s) did not go out' +
      (failedTotal > msgs.length ? ' (showing the newest ' + msgs.length + ' of ' + failedTotal + ')' : '') +
      '. Each row carries the mail provider\'s own reason.';
    // A PERMANENT refusal is a cause to fix, not a button to press. The split is the SERVER's, read
    // from the rows' own `permanent:` reason (`summary` in the same answer), so this sentence can
    // never disagree with the row beside it — and the retryable count is what a Retry can act on.
    if (permanent !== null && permanent > 0) {
      line += ' ' + permanent + ' of them the mail service refused permanently — correct the address or ' +
        'this account\'s sending setup before retrying. ' + (failedTotal - permanent) +
        ' can be retried as they are.';
    }
    el.innerHTML = '<p class="muted">' + fh(line) + '</p>' +
      '<table class="table"><thead><tr><th>When</th><th>To</th><th>Subject</th><th>Reason</th><th></th></tr></thead><tbody>' +
      msgs.map(function (m) {
        const to = m.to_address || m.recipient || '—';
        const subj = m.subject || '(no subject)';
        const why = (m.error_message || 'the provider gave no reason').replace(/^suppressed:\s*/i, '');
        return '<tr><td>' + fh(fmtDate(m.created_at)) + '</td><td>' + fh(to) + '</td><td>' + fh(subj) +
          '</td><td><span title="' + escapeHtml(why) + '">' + fh(why.length > 150 ? why.slice(0, 150) + '…' : why) +
          '</span></td><td><button class="btn btn-secondary btn-sm" onclick="mailFailRetry(\'' + m.id +
          '\')">Retry now</button></td></tr>';
      }).join('') + '</tbody></table>';
  } catch (e) {
    el.innerHTML = '<p class="muted">Could not read email sends: ' + fh(e.message) + '</p>';
  }
}

function mailFailRetry(id) {
  confirmThen('Retry this email from the start of the retry ladder?', function () {
    API.post('/comms/messages/' + encodeURIComponent(id) + '/retry', {})
      .then(function (r) { toast((r && r.message) ? r.message : 'Queued again', 'success'); mailFailLoad(); })
      .catch(function (e) { toast('Could not retry: ' + e.message, 'error'); mailFailLoad(); });
  });
}
