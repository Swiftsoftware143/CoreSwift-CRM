/* CoreSwift console module: operator-actions
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */



// ── OPERATOR ACTIONS (2026-11-21) ────────────────────────────────────────────────────────────────
// The list of what an operator can do comes FROM the server (GET /api/admin/chat-action/intents), so
// this screen can never offer an action the API would refuse, and the result it shows is the API's own
// answer. Creating an account goes through the one engine that already knows how — not a second
// implementation of tenant creation living in the browser.
var OPS = { intents: [] };

function opsShell() {
  return pageHeader('Operator Actions', 'The handful of things an operator can do on a customer account',
    '<button class="btn btn-secondary btn-sm" onclick="opsLoad()">↻ Reload</button>') +
    '<div class="card"><div class="card-body">' +
      '<p style="color:var(--text-secondary);margin:0 0 12px">Each action below is run by the server exactly as an agent would run it. The list is read from the API, never typed here.</p>' +
      '<div id="opsIntents"><div class="loading-wrap"><div class="spinner"></div> Asking the server what it can do…</div></div>' +
      '<div id="opsForm" style="margin-top:16px"></div>' +
    '</div></div>' +
    '<div id="opsResult"></div>';
}

async function opsLoad() {
  const el = document.getElementById('opsIntents');
  if (!el) return;
  try {
    const d = await API.get('/admin/chat-action/intents');
    OPS.intents = (d && Array.isArray(d.intents)) ? d.intents : [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--text-secondary)">Could not read the action list: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  el.innerHTML = OPS.intents.length
    ? dataTable(['Action', 'What it does', 'Needs'], OPS.intents.map(function (i) {
        return ['<strong>' + escapeHtml(i.name) + '</strong>', escapeHtml(i.description || ''),
                '<code>' + escapeHtml((i.required_fields || []).join(', ') || '—') + '</code>'];
      }), '')
    : '<p style="color:var(--text-secondary)">The server offered no actions.</p>';
  opsPick(OPS.intents.length ? OPS.intents[0].name : '');
}

function opsPick(name) {
  const box = document.getElementById('opsForm');
  if (!box || !name) return;
  const it = OPS.intents.find(function (x) { return x.name === name; });
  if (!it) { box.innerHTML = ''; return; }
  const fields = (it.required_fields || []).map(function (f) {
    return '<div class="form-group"><label>' + escapeHtml(f) + '</label><input type="text" data-ops-field="' + escapeHtmlAttr(f) + '" placeholder="' + escapeHtml(f) + '"></div>';
  }).join('');
  const optional = (it.optional_fields || []).length
    ? '<p style="color:var(--text-secondary);font-size:12px;margin:0 0 8px">Optional: <code>' + escapeHtml((it.optional_fields || []).join(', ')) + '</code></p>' : '';
  const opts = OPS.intents.map(function (x) {
    return '<option value="' + escapeHtmlAttr(x.name) + '"' + (x.name === name ? ' selected' : '') + '>' + escapeHtml(x.name) + '</option>';
  }).join('');
  box.innerHTML = '<div class="form-group"><label for="opsIntent">Action</label><select id="opsIntent" onchange="opsPick(this.value)">' + opts + '</select></div>' +
    fields + optional + '<button type="button" class="btn btn-primary" id="opsRun">Run it</button>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:10px 0 0">Creating an account makes a real customer account and mints its API key. Nothing here can be undone from this screen.</p>';
  const run = document.getElementById('opsRun');
  if (run) run.onclick = function () { opsRun(name); };
}

async function opsRun(name) {
  const params = {};
  document.querySelectorAll('[data-ops-field]').forEach(function (inp) { params[inp.getAttribute('data-ops-field')] = inp.value.trim(); });
  const box = document.getElementById('opsResult');
  if (box) box.innerHTML = '<div class="card"><div class="card-body"><div class="loading-wrap"><div class="spinner"></div> Running…</div></div></div>';
  try {
    const r = await API.post('/admin/chat-action', { intent: name, params: params });
    if (box) box.innerHTML = '<div class="card"><div class="card-body"><h3 style="margin:0 0 6px">The server answered</h3>' +
      '<pre style="white-space:pre-wrap;font-size:12px;margin:0">' + escapeHtml(JSON.stringify(r, null, 2)) + '</pre></div></div>';
    toast('Done', 'success');
  } catch (e) {
    if (box) box.innerHTML = '<div class="card"><div class="card-body"><h3 style="margin:0 0 6px">It was refused</h3>' +
      '<p style="color:var(--text-secondary);margin:0">' + escapeHtml(e.message || String(e)) + '</p></div></div>';
    toast('Refused: ' + (e.message || e), 'error');
  }
}
TAB_RENDERERS['operator-actions'] = opsShell;
TAB_LOADERS['operator-actions'] = function () { opsLoad(); };

// ── Tag provisioning ────────────────────────────────────────────────────────────────────────────────
// The operator's half of the tag → free account contract. Two apps in the suite POST an agreed tag to
// this app's /api/v1/internal/provision-free-account, and this app decides — from the two settings on
// this screen — whether that handoff mints an account and which plan it lands on. The settings were
// written by `admin_actions::provisioning_config` and their only editor was curl, so the person who
// owns the decision had no control. Platform operators only: the route sits behind the ADMIN group,
// which the sidebar renders solely for a platform sign-in, and every /api/admin/* path 403s for a
// tenant owner.
function provisioningShell() {
  return pageHeader('Tag Provisioning',
    'When another app in the suite applies one of the agreed tags to a contact, that tag can create a free account here and email the person their login. This screen is that switch, and the plan a new account starts on.') +
    card('Tags that create accounts',
      '<div id="provPanel"><p class="muted" style="margin:0">Loading…</p></div>');
}
TAB_RENDERERS['provisioning'] = provisioningShell;
TAB_LOADERS['provisioning'] = function () { provisioningLoad(); };

async function provisioningLoad() {
  const el = document.getElementById('provPanel');
  if (!el) return;
  try {
    const d = await API.get('/admin/provisioning-config');
    const plans = (d && d.free_plans) || [];
    const current = (d && d.entry_plan_slug) || '';
    const opts = plans.map(function (p) {
      const slug = String(p.slug || '');
      return '<option value="' + escapeHtml(slug) + '"' + (slug === current ? ' selected' : '') + '>' +
        escapeHtml(p.name || slug) + ' (' + escapeHtml(slug) + ')</option>';
    }).join('');
    const on = !!(d && d.enabled);
    el.innerHTML =
      '<label class="toggle" style="display:flex;gap:8px;align-items:center;margin:0 0 6px">' +
        '<input type="checkbox" id="provEnabled"' + (on ? ' checked' : '') + '>' +
        '<span>A matching tag creates a free account here and emails the login</span></label>' +
      '<p class="muted" style="margin:0 0 16px;font-size:13px">Switched off, the tag still moves the contact between apps — it just makes no account here.</p>' +
      '<label style="display:block;margin:0 0 16px"><span style="display:block;font-weight:600;margin-bottom:4px">Plan a new account starts on</span>' +
        (opts
          ? '<select id="provPlan" style="min-width:280px;padding:8px 10px">' + opts + '</select>'
          : '<span class="muted">This app has no free plan, so no tag can mint an account here until one exists.</span>') +
      '</label>' +
      '<button class="btn btn-primary" onclick="provisioningSave()">Save</button>' +
      '<p id="provNote" style="display:none;margin:12px 0 0;font-size:13px"></p>' +
      '<p class="muted" style="margin:16px 0 0;font-size:12px">Handoffs arrive from ' +
        escapeHtml((d && d.source_app) || 'another app') + ' at ' +
        escapeHtml((d && d.endpoint) || 'this app\'s account door') +
        '. A plan listed here must be free and active, or the door refuses the handoff.</p>' +
      '<p class="muted" style="margin:6px 0 0;font-size:12px">Right now: ' +
        (on ? '<b>on</b> — a matching tag creates an account on ' + escapeHtml(current || 'the free plan')
            : '<b>off</b> — a matching tag creates no account') + '.</p>';
  } catch (e) {
    el.innerHTML = '<p style="color:var(--text-secondary);margin:0">' +
      escapeHtml(readFailed('the tag provisioning settings')) + ' ' +
      escapeHtml(e.message || String(e)) + '</p>';
  }
}

async function provisioningSave() {
  const en = document.getElementById('provEnabled');
  const pl = document.getElementById('provPlan');
  const note = document.getElementById('provNote');
  const body = { enabled: !!(en && en.checked) };
  if (pl && pl.value) body.entry_plan_slug = pl.value;
  try {
    const r = await API.put('/admin/provisioning-config', body);
    if (note) {
      note.style.display = 'block';
      note.style.color = 'var(--success)';
      note.textContent = (r && r.enabled)
        ? 'Saved. A matching tag now creates a free account on ' + ((r.entry_plan_slug) || body.entry_plan_slug || 'the free plan') + ' and emails the login.'
        : 'Saved. A matching tag now moves the contact between apps and creates no account here.';
    }
    toast('Saved', 'success');
  } catch (e) {
    if (note) {
      note.style.display = 'block';
      note.style.color = '#b91c1c';
      note.textContent = 'Not saved: ' + (e.message || String(e));
    }
    toast('Not saved: ' + (e.message || e), 'error');
  }
}