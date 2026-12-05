/* CoreSwift console module: monitoring
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- MONITORING
function monitoringShell() {
  return pageHeader('Monitoring', 'Account health signals and thresholds',
    '<button class="btn btn-primary btn-sm" onclick="monNewThreshold()">+ New Threshold</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="loadMonitoringTab()">↻ Refresh</button>') +
  '<div id="monHealthWrap"></div>' +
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
    let h = card('Inboxes',
      dataTable(['Name', 'Forward address', 'Created', 'Actions'],
        inboxes.map(function (i) {
          return [fh(i.name), fh(i.email_fwd), i.created_at ? new Date(i.created_at).toLocaleDateString() : '—',
            '<button class="btn btn-ghost btn-xs" onclick="wgDeleteInbox(\'' + i.id + '\')">Delete</button>'];
        }), 'No inboxes yet — create one before adding a widget.'), '');
    h += '<br>' + card('Widgets',
      dataTable(['Name', 'Slug', 'Inbox', 'Position', 'Active', 'Actions'],
        widgets.map(function (w) {
          const inb = inboxes.find(function (i) { return i.id === w.inbox_id; });
          return [fh(w.name), fh(w.slug), inb ? fh(inb.name) : '—', fh(w.position),
            w.is_active ? '<span class="badge badge-success">yes</span>' : '<span class="badge badge-muted">no</span>',
            '<button class="btn btn-ghost btn-xs" onclick="wgDeleteWidget(\'' + w.id + '\')">Delete</button>'];
        }), 'No widgets yet.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Widgets', e); }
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
  try {
    await API.post('/widgets', {
      name: name,
      theme_color: (document.getElementById('wgColor').value || '').trim() || null,
      greeting: (document.getElementById('wgGreeting').value || '').trim() || null,
      position: document.getElementById('wgPos').value
    });
    closeModal(); toast('Widget created', 'success'); loadWidgetsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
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
TAB_RENDERERS['widgets'] = widgetsShell;
TAB_LOADERS['monitoring'] = function () { loadMonitoringTab(); monShowHealth(); };
TAB_LOADERS['widgets'] = loadWidgetsTab;

function monCancelDelayed(id) {
  confirmThen('Cancel this scheduled follow-up?', function () {
    API.del('/events/delayed/' + encodeURIComponent(id))
      .then(function () { toast('Scheduled action cancelled', 'success'); ruleLoadScheduled(); })
      .catch(function (e) { toast('Could not cancel: ' + e.message, 'error'); });
  });
}