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
var OPS = { intents: [], tr: { listing: '', ids: [], expires: '' } };

function opsShell() {
  return pageHeader('Operator Actions', 'The handful of things an operator can do on a company account',
    '<button class="btn btn-secondary btn-sm" onclick="opsLoad()">↻ Reload</button>') +
    '<div class="card"><div class="card-body">' +
      '<p style="color:var(--text-secondary);margin:0 0 12px">Each action below is run by the server exactly as an agent would run it. The list is read from the API, never typed here.</p>' +
      '<div id="opsIntents"><div class="loading-wrap"><div class="spinner"></div> Asking the server what it can do…</div></div>' +
      '<div id="opsForm" style="margin-top:16px"></div>' +
    '</div></div>' +
    '<div id="opsResult"></div>' +
    card('Test rows',
      '<p style="color:var(--text-secondary);margin:0 0 10px">Rows that PROVE from themselves that they are test data: a non-routable address, a machine-minted local part, or an account stamped as a harness. A row that is merely unused, empty or oddly named is reported and kept — a name shape is not proof.</p>' +
      '<button type="button" class="btn btn-secondary" id="trPreview" onclick="opsTestRowsPreview()">Preview what would be removed</button>' +
      '<span id="trWhen" style="margin-left:10px;font-size:12px;color:var(--text-secondary)"></span>' +
      '<div id="trBody" style="margin-top:14px"></div>');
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
    '<p style="color:var(--text-secondary);font-size:12px;margin:10px 0 0">Creating an account makes a real company account and mints its API key. Nothing here can be undone from this screen.</p>';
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
TAB_LOADERS['operator-actions'] = function () { opsLoad(); opsTestRowsPreview(); };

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
      '<label class="toggle" style="display:flex;gap:8px;align-items:center;margin:0 0 6px">' +
        '<input type="checkbox" id="provHubWelcome"' + (d && d.hub_welcome_email_enabled ? ' checked' : '') + '>' +
        '<span>Email a welcome link to owners of accounts Agent Hub creates</span></label>' +
      '<p class="muted" style="margin:0 0 16px;font-size:13px">Off, Agent Hub can still create the account and its calendar. The owner just is not emailed.</p>' +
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
  const hw = document.getElementById('provHubWelcome');
  if (hw) body.hub_welcome_email_enabled = hw.checked;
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
// ── TEST ROWS (2026-12-11) ─────────────────────────────────────────────────────────────────────────
// POST /api/v1/admin/test-rows is the standing "remove test rows" control (David, 2026-11-30: "My rule
// always makes exceptions for test data"), and its only caller was curl — the operator who owns the
// decision had no screen. This card IS that screen and it renders the SERVER's own answer: the tier
// counts, each account's refusal reason, and the harness-stamped accounts it reports. Nothing is
// decided here: the delete arm is behind the server's own typed phrase and appears only when the dry
// run hands back ids it will accept.
function trTable(headers, rows) {
  if (!rows || !rows.length) return '<p style="color:var(--text-secondary);margin:0">Nothing in this group.</p>';
  var head = '<tr>' + headers.map(function (h) { return '<th>' + escapeHtml(h) + '</th>'; }).join('') + '</tr>';
  var body = rows.map(function (r) {
    return '<tr>' + r.map(function (c) { return '<td>' + c + '</td>'; }).join('') + '</tr>';
  }).join('');
  return '<div class="table-wrap"><table><thead>' + head + '</thead><tbody>' + body + '</tbody></table></div>';
}

async function opsTestRowsPreview() {
  var box = document.getElementById('trBody');
  var btn = document.getElementById('trPreview');
  if (!box) return;
  if (btn) btn.disabled = true;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Asking the server which rows prove themselves test data…</div>';
  try {
    var d = await API.post('/v1/admin/test-rows', { dry_run: true });
    OPS.tr.listing = d.listing || '';
    OPS.tr.ids = Array.isArray(d.deletable_ids) ? d.deletable_ids : [];
    OPS.tr.expires = d.listing_expires_at || '';
    box.innerHTML = trSummary(d) + trWorkspaceBlock(d) + trProbeBlock(d) + trDeleteArm();
    var when = document.getElementById('trWhen');
    if (when) when.textContent = 'Read at ' + new Date().toLocaleTimeString();
  } catch (e) {
    box.innerHTML = '<p style="color:var(--text-secondary);margin:0">' + escapeHtml(readFailed('the test-row census')) + ' ' + escapeHtml(e.message || String(e)) + '</p>';
  }
  if (btn) btn.disabled = false;
}

function trSummary(d) {
  var t = d.totals || {};
  var n = function (v) { return String(v == null ? 0 : v); };
  return '<p style="margin:0 0 6px"><strong>Nothing has been deleted.</strong> ' +
    'Tier A (non-routable address): <strong>' + n(t.tier_a) + '</strong> · ' +
    'Tier B (machine identity): <strong>' + n(t.tier_b) + '</strong> · ' +
    'Tier C (reported only): <strong>' + n(t.tier_c) + '</strong> · ' +
    'Machinery kept: <strong>' + n(t.protected) + '</strong> · ' +
    'Harness accounts: <strong>' + n(d.probe_workspace_count) + '</strong></p>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 12px">' + escapeHtml(d.note || '') + '</p>';
}

function trWorkspaceBlock(d) {
  var ws = d.workspaces || [];
  if (!ws.length) return '';
  var rows = ws.map(function (w) {
    var c = w.counts || {};
    var status = w.refused
      ? '<span style="color:#b45309">kept — ' + escapeHtml(w.refusal || 'refused') + '</span>'
      : (w.deletable ? '<strong>' + w.deletable + ' row(s) may be removed</strong>'
                     : '<span style="color:var(--text-secondary)">nothing here may be removed</span>');
    return [escapeHtml(w.workspace || w.slug || '—'),
            String(c.tier_a || 0), String(c.tier_b || 0), String(c.tier_c || 0),
            status];
  });
  return '<h3 style="margin:14px 0 6px;font-size:14px">Contacts, by account</h3>' +
    trTable(['Account', 'Tier A', 'Tier B', 'Tier C', 'What happens'], rows);
}

function trProbeBlock(d) {
  var ps = d.probe_workspaces || [];
  if (!ps.length) {
    return '<h3 style="margin:14px 0 6px;font-size:14px">Harness accounts</h3>' +
      '<p style="color:var(--text-secondary);margin:0">No account on this account is stamped as a harness.</p>';
  }
  var rows = ps.map(function (w) {
    var state = w.deletable
      ? '<span style="color:#047857">removable</span>'
      : '<span style="color:#b45309">kept — ' + escapeHtml(w.refusal || 'guarded') + '</span>';
    var act = w.deletable
      ? '<button type="button" class="btn btn-secondary btn-sm" onclick="opsRetireWorkspace(\'' +
        escapeHtmlAttr(w.tenant_id || '') + '\',\'' + escapeHtmlAttr(w.workspace || w.slug || '') + '\')">Retire</button>'
      : '';
    return [escapeHtml(w.workspace || w.slug || '—'), String(w.members || 0), String(w.contacts || 0),
            state, escapeHtml(w.why || ''), act];
  });
  return '<h3 style="margin:14px 0 6px;font-size:14px">Harness accounts</h3>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 6px">A harness account is one this fleet stamped as a probe. Retiring it deletes it and everything inside it — the server refuses a portfolio company and the account you are signed in as.</p>' +
    trTable(['Account', 'People', 'Contacts', 'Removal', 'Why the server says so', ''], rows);
}

function trDeleteArm() {
  if (!OPS.tr.ids.length) {
    return '<p style="color:var(--text-secondary);margin:12px 0 0">No contact row on this list can be removed right now, so the delete control is hidden. A row in an account where a person signs in is refused wholesale, and machinery is never removed.</p>';
  }
  return '<div style="margin-top:14px;padding:12px;border:1px solid #fca5a5;border-radius:8px;background:#fef2f2">' +
    '<h3 style="margin:0 0 6px;font-size:14px">Remove the ' + OPS.tr.ids.length + ' row(s) that prove themselves test data</h3>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">Exactly those ' + OPS.tr.ids.length + ' row(s) and nothing else. The server re-checks every one of them inside the delete and refuses the whole request if one changed since this preview.</p>' +
    '<label style="display:block;margin:0 0 8px"><span style="display:block;font-weight:600;margin-bottom:4px">Type DELETE TEST ROWS to confirm</span>' +
    '<input type="text" id="trConfirm" autocomplete="off" style="min-width:280px;padding:8px 10px"></label>' +
    '<button type="button" class="btn btn-primary" id="trDelete" onclick="opsTestRowsDelete()">Delete these rows</button>' +
    '</div>';
}

async function opsTestRowsDelete() {
  var inp = document.getElementById('trConfirm');
  var phrase = ((inp && inp.value) || '').trim();
  if (phrase !== 'DELETE TEST ROWS') {
    toast('Type the phrase exactly: DELETE TEST ROWS', 'error');
    return;
  }
  if (!OPS.tr.ids.length || !OPS.tr.listing) {
    toast('Run the preview again — that listing has expired.', 'error');
    opsTestRowsPreview();
    return;
  }
  var btn = document.getElementById('trDelete');
  if (btn) btn.disabled = true;
  try {
    var r = await API.post('/v1/admin/test-rows', {
      dry_run: false, ids: OPS.tr.ids, confirm: phrase, listing: OPS.tr.listing
    });
    toast('Removed ' + (r.deleted || 0) + ' test row(s)', 'success');
    OPS.tr.ids = [];
    await opsTestRowsPreview();
  } catch (e) {
    toast('Not removed: ' + (e.message || e), 'error');
    if (btn) btn.disabled = false;
  }
}

// RETIRE A HARNESS WORKSPACE (2026-12-11). The census has always REPORTED these as removable while the
// only door that could act (POST /api/admin/tenants/bulk-delete) had no caller in the console — so the
// operator could see "removable" and had no way to remove it. This is that caller. The server owns every
// guard: it refuses a portfolio company and the account the caller is signed in as, and it answers
// per id, so a refusal names the row that was kept instead of sinking the batch.
async function opsRetireWorkspace(id, name) {
  if (!id) return;
  confirmThen('Retire the test account "' + name + '"? Everything inside it is deleted with it. A portfolio company, or the account you are signed in as, is always refused.', function () {
    opsRetireWorkspaceRun(id, name);
  });
}

async function opsRetireWorkspaceRun(id, name) {
  try {
    var r = await API.post('/admin/tenants/bulk-delete', { ids: [id] });
    // The server answers `deleted` as a COUNT and `deleted_ids` as the list (measured on the handler:
    // `"deleted": deleted.len(), "deleted_ids": deleted`) — reading `deleted` as an array would report
    // a refusal for every success.
    var doneCount = (r && Number.isFinite(r.deleted)) ? r.deleted : 0;
    var failed = (r && Array.isArray(r.failed)) ? r.failed : [];
    if (doneCount > 0) {
      toast('Retired ' + name, 'success');
    } else {
      var why = failed.length ? (failed[0].error || failed[0].reason || 'not removed') : 'not removed';
      toast('Not retired: ' + why, 'error');
    }
  } catch (e) {
    toast('Not retired: ' + (e.message || e), 'error');
  }
  opsTestRowsPreview();
}
