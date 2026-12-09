/* CoreSwift console module: Playbooks (kanban: the versioned playbook store had no screen)
 *
 * WHY THIS FILE EXISTS: `src/playbooks/` shipped a complete, plan-gated, versioned definition store
 * (list / read / create / append-a-version, with a cycle check that refuses a loop by naming it) and
 * NOTHING in either console ever called it. Measured 2026-12-09: GET /api/playbooks answered
 * {"playbooks":[]} for the operator's own workspace — the feature was unreachable, so no customer
 * could ever create one. A backend route with no UI is a defect, not a feature.
 *
 * The screen is the store's own vocabulary, in plain English: a playbook has a goal, who it applies
 * to, an ordered list of steps, and the conditions that stop it. Every save appends a version, so
 * "what did this run use" is answerable later. The client validates only what it can say clearly;
 * the SERVER stays the authority (duplicate name, loop refusal, plan capacity).
 */

// ---------------------------------------------------------------- PLAYBOOKS
var PB = { rows: [], editing: null, busy: false };

function pbShell() {
  return pageHeader('Playbooks',
    'A written plan: the goal, who it applies to, the steps in order, and what stops it. Every save is a new version, so a run can always be read against the plan it used.',
    '<button class="btn btn-primary btn-sm" data-ops="pb-new" onclick="pbNew()">+ New playbook</button>') +
    '<div id="pbWrap" data-ops="playbooks"><div class="loading-wrap"><div class="spinner"></div> Loading playbooks…</div></div>';
}

async function pbLoad() {
  var wrap = document.getElementById('pbWrap');
  if (!wrap) return;
  try {
    var res = await API.get('/playbooks');
    PB.rows = (res && res.playbooks) || [];
    pbRender();
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">' +
      escapeHtml(readFailed('your playbooks')) + '</p></div></div>';
  }
}

function pbRender() {
  var wrap = document.getElementById('pbWrap');
  if (!wrap) return;
  var rows = PB.rows.map(function (p) {
    return [
      '<strong>' + escapeHtml(p.name) + '</strong>' +
        (p.template_code ? ' <span class="badge badge-muted">' + escapeHtml(p.template_code) + '</span>' : ''),
      escapeHtml(pbText(p.goal)),
      escapeHtml(String(p.step_count == null ? 0 : p.step_count)),
      'v' + escapeHtml(String(p.current_version == null ? 1 : p.current_version)),
      p.updated_at ? escapeHtml(new Date(p.updated_at).toLocaleString()) : '—',
      '<button class="btn btn-secondary btn-xs" data-pb-open="' + escapeHtmlAttr(String(p.id)) + '">Open</button>'
    ];
  });
  wrap.innerHTML = card('Your playbooks',
    (PB.rows.length
      ? '<p style="color:var(--text-secondary);margin:0 0 10px">' + escapeHtml(String(PB.rows.length)) +
        ' saved. A version is never overwritten — opening a playbook shows every version it has had.</p>' +
        dataTable(['Name', 'Goal', 'Steps', 'Version', 'Last saved', ''], rows, '')
      : '<div class="empty-state" style="padding:14px 0"><div class="empty-icon">📘</div>' +
        '<h3 style="margin:6px 0">No playbooks yet</h3>' +
        '<p style="color:var(--text-secondary);margin:0 0 12px">A playbook is how a plan is written down once and followed every time: the goal, who it applies to, the steps in order, and the conditions that stop it.</p>' +
        '<button class="btn btn-primary btn-sm" onclick="pbNew()">+ Write the first one</button></div>'),
    '');
}

// A goal / audience rule may arrive as a string, an object or a list (the schema accepts all
// three). Print it as one readable line rather than dumping JSON at the customer.
function pbText(v) {
  if (v === null || v === undefined || v === '') return '—';
  if (typeof v === 'string') return v;
  if (Array.isArray(v)) return v.map(pbText).filter(function (x) { return x !== '—'; }).join(', ') || '—';
  if (typeof v === 'object') {
    var parts = [];
    Object.keys(v).forEach(function (k) {
      var val = v[k];
      parts.push(k + ': ' + (typeof val === 'object' && val !== null ? JSON.stringify(val) : String(val)));
    });
    return parts.join(' · ') || '—';
  }
  return String(v);
}

// ---------------------------------------------------------------- THE BUILDER
// Steps are read from the DOM at save time (no state re-render), so typing can never be lost by a
// repaint. `next` options are rebuilt from the ids actually present.
function pbStepRow(s, index) {
  s = s || {};
  var types = [['send', 'Send a message'], ['wait', 'Wait'], ['condition', 'Check a condition'],
    ['split_test', 'A/B test'], ['end', 'End']];
  var opts = types.map(function (t) {
    return '<option value="' + t[0] + '"' + (s.type === t[0] ? ' selected' : '') + '>' + t[1] + '</option>';
  }).join('');
  return '<tr data-pb-step="' + index + '">' +
    '<td><input type="text" data-pb-id value="' + escapeHtmlAttr(s.id || ('s' + (index + 1))) + '" style="width:90px" aria-label="Step name"></td>' +
    '<td><select data-pb-type aria-label="Step type">' + opts + '</select></td>' +
    '<td><input type="text" data-pb-delay value="' + escapeHtmlAttr(s.delay == null ? '' : String(s.delay)) + '" placeholder="e.g. 2 days" style="width:110px" aria-label="Wait"></td>' +
    '<td><select data-pb-next aria-label="Then go to"><option value="">— end —</option></select></td>' +
    '<td><button type="button" class="btn btn-ghost btn-xs" data-pb-remove aria-label="Remove this step">✕</button></td>' +
  '</tr>';
}

function pbBuilder(def) {
  def = def || {};
  var steps = Array.isArray(def.steps) ? def.steps : [];
  var stops = Array.isArray(def.stop_conditions) ? def.stop_conditions : ['They reply', 'They opt out'];
  var rows = steps.length ? steps.map(pbStepRow).join('') : pbStepRow({ id: 's1', type: 'send' }, 0);
  return '' +
    '<div class="form-group"><label for="pbName">Name</label>' +
      '<input type="text" id="pbName" value="' + escapeHtmlAttr(def.__name || '') + '" placeholder="e.g. Trial follow-up" maxlength="200"></div>' +
    '<div class="form-group"><label for="pbGoal">Goal</label>' +
      '<input type="text" id="pbGoal" value="' + escapeHtmlAttr(pbText(def.goal) === '—' ? '' : pbText(def.goal)) + '" placeholder="e.g. turn a trial into a paying account">' +
      '<p class="form-hint">One sentence: what this plan is for.</p></div>' +
    '<div class="form-group"><label for="pbAudience">Who it applies to</label>' +
      '<input type="text" id="pbAudience" value="' + escapeHtmlAttr(pbText(def.audience_rule) === '—' ? '' : pbText(def.audience_rule)) + '" placeholder="e.g. contacts tagged Trial who are not customers">' +
      '<p class="form-hint">The rule that picks the people. Write it the way you would say it.</p></div>' +
    '<div class="form-group"><label>Steps, in order</label>' +
      '<div class="table-wrap"><table><thead><tr><th>Step</th><th>What happens</th><th>Wait</th><th>Then go to</th><th></th></tr></thead>' +
      '<tbody id="pbSteps">' + rows + '</tbody></table></div>' +
      '<button type="button" class="btn btn-secondary btn-sm" id="pbAddStep" style="margin-top:8px">+ Add a step</button>' +
      '<p class="form-hint">“Then go to” chains the steps. A step that loops back to one already taken is refused at save — a person would be sent round for ever.</p></div>' +
    '<div class="form-group"><label for="pbStops">Conditions that stop it</label>' +
      '<textarea id="pbStops" rows="3" placeholder="One per line">' + escapeHtml(stops.map(String).join('\n')) + '</textarea>' +
      '<p class="form-hint">At least one, and never empty: the reasons a run ends early (they replied, they opted out, they became a customer).</p></div>' +
    '<div id="pbOut" data-ops="pb-result" style="margin-top:8px"></div>';
}

function pbNew() {
  PB.editing = null;
  showModal('New playbook', pbBuilder({}), 
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="pbSave">Save playbook</button>', true);
  pbWireBuilder(null);
}

function pbRefreshNexts() {
  var ids = [].slice.call(document.querySelectorAll('[data-pb-id]')).map(function (el) { return el.value.trim(); });
  [].slice.call(document.querySelectorAll('[data-pb-step]')).forEach(function (tr) {
    var sel = tr.querySelector('[data-pb-next]');
    if (!sel) return;
    var mine = tr.querySelector('[data-pb-id]');
    var keep = sel.getAttribute('data-keep') || sel.value || '';
    sel.innerHTML = '<option value="">— end —</option>' + ids.filter(function (id) {
      return id && (!mine || id !== mine.value.trim());
    }).map(function (id) {
      return '<option value="' + escapeHtmlAttr(id) + '"' + (id === keep ? ' selected' : '') + '>' + escapeHtml(id) + '</option>';
    }).join('');
  });
}

function pbWireBuilder() {
  var add = document.getElementById('pbAddStep');
  if (add) add.onclick = function () {
    var body = document.getElementById('pbSteps');
    if (!body) return;
    var n = body.querySelectorAll('[data-pb-step]').length;
    body.insertAdjacentHTML('beforeend', pbStepRow({ id: 's' + (n + 1), type: 'send' }, n));
    pbRefreshNexts();
  };
  var steps = document.getElementById('pbSteps');
  if (steps) {
    steps.onclick = function (ev) {
      var rm = ev.target.closest ? ev.target.closest('[data-pb-remove]') : null;
      if (!rm) return;
      var tr = rm.closest('tr');
      if (tr) tr.parentNode.removeChild(tr);
      pbRefreshNexts();
    };
    steps.oninput = function (ev) {
      if (ev.target && ev.target.hasAttribute && ev.target.hasAttribute('data-pb-id')) pbRefreshNexts();
    };
  }
  pbRefreshNexts();
  // Seed "then go to" from the definition's own links, once the options exist.
  if (PB.editing && Array.isArray(PB.editing.steps)) {
    var trs = [].slice.call(document.querySelectorAll('[data-pb-step]'));
    PB.editing.steps.forEach(function (s, i) {
      var want = s && (s.next || s.goto || s.target);
      if (want && trs[i]) {
        var sel = trs[i].querySelector('[data-pb-next]');
        if (sel) { sel.setAttribute('data-keep', want); sel.value = want; }
      }
    });
  }
  var save = document.getElementById('pbSave');
  if (save) save.onclick = pbSave;
}

function pbCollect() {
  var name = (document.getElementById('pbName') || {}).value || '';
  var goal = (document.getElementById('pbGoal') || {}).value || '';
  var audience = (document.getElementById('pbAudience') || {}).value || '';
  var stops = String((document.getElementById('pbStops') || {}).value || '')
    .split('\n').map(function (s) { return s.trim(); }).filter(Boolean);
  // A step may carry fields this screen does not edit (branches / conditions / split_test arms, a
  // template's own extras). Merge each row back over the step it came from, by id, so saving here
  // can never silently drop an arm the schema — and the cycle check — reads.
  var prev = {};
  var baseDef = (PB.editing && PB.editing.definition) ? PB.editing.definition : {};
  (Array.isArray(baseDef.steps) ? baseDef.steps : []).forEach(function (s) {
    if (s && s.id) prev[String(s.id)] = s;
  });
  var steps = [].slice.call(document.querySelectorAll('[data-pb-step]')).map(function (tr) {
    var id = ((tr.querySelector('[data-pb-id]') || {}).value || '').trim();
    var type = (tr.querySelector('[data-pb-type]') || {}).value || '';
    var delay = ((tr.querySelector('[data-pb-delay]') || {}).value || '').trim();
    var next = (tr.querySelector('[data-pb-next]') || {}).value || '';
    var step = {};
    if (prev[id]) Object.keys(prev[id]).forEach(function (k) { step[k] = prev[id][k]; });
    step.id = id;
    step.type = type;
    if (delay) step.delay = delay; else delete step.delay;
    if (next) step.next = next; else { delete step.next; delete step.goto; delete step.target; }
    return step;
  });
  return { name: name.trim(), goal: goal.trim(), audience_rule: audience.trim(), stops: stops, steps: steps, base: baseDef };
}

function pbProblem(f) {
  if (!PB.editing && !f.name) return 'Give the playbook a name.';
  if (!f.goal) return 'Say what the playbook is for — the goal is what a run is measured against.';
  if (!f.audience_rule) return 'Say who it applies to, in your own words.';
  if (!f.steps.length) return 'A playbook needs at least one step.';
  for (var i = 0; i < f.steps.length; i++) {
    if (!f.steps[i].id) return 'Step ' + (i + 1) + ' needs a name (for example s1).';
    if (!f.steps[i].type) return 'Step ' + (i + 1) + ' needs to say what happens.';
  }
  if (!f.stops.length) return 'Add at least one condition that stops it — a playbook without a stop condition is refused.';
  return '';
}

async function pbSave() {
  var out = document.getElementById('pbOut');
  if (PB.busy) return;
  var f = pbCollect();
  var problem = pbProblem(f);
  if (problem) { if (out) out.innerHTML = '<p style="color:var(--error);margin:0">' + escapeHtml(problem) + '</p>'; return; }
  var definition = {};
  Object.keys(f.base || {}).forEach(function (k) { definition[k] = f.base[k]; });
  definition.goal = f.goal;
  definition.audience_rule = f.audience_rule;
  definition.steps = f.steps;
  definition.stop_conditions = f.stops;
  PB.busy = true;
  var btn = document.getElementById('pbSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Saving…'; }
  try {
    var res;
    if (PB.editing && PB.editing.id) {
      res = await API.post('/playbooks/' + encodeURIComponent(PB.editing.id) + '/versions', { definition: definition });
    } else {
      res = await API.post('/playbooks', { name: f.name, definition: definition });
    }
    toast(PB.editing ? 'Saved as version ' + ((res && res.current_version) || '') : 'Playbook saved', 'success');
    closeModal();
    PB.editing = null;
    pbLoad();
  } catch (e) {
    // The server's own sentence is the useful one: a loop names its path, a duplicate names the
    // playbook, a plan limit names the number. planGateText adds the upgrade pointer only when the
    // plan is what refused it.
    var msg = (e && e.planGate) ? planGateText(e) : ((e && e.message) || 'That did not save.');
    if (out) out.innerHTML = '<p style="color:var(--error);margin:0">' + escapeHtml(String(msg)) + '</p>';
  } finally {
    PB.busy = false;
    if (btn) { btn.disabled = false; btn.textContent = 'Save playbook'; }
  }
}

// ---------------------------------------------------------------- OPEN ONE
async function pbOpen(id) {
  var d = null;
  try { d = await API.get('/playbooks/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not open it: ' + ((e && e.message) || e), 'error'); return; }
  var pb = (d && d.playbook) || {};
  var def = (d && d.definition) || {};
  var steps = Array.isArray(def.steps) ? def.steps : [];
  var stops = Array.isArray(def.stop_conditions) ? def.stop_conditions : [];
  var versions = (d && Array.isArray(d.versions)) ? d.versions : [];
  var stepRows = steps.map(function (s, i) {
    return [escapeHtml(String(i + 1)) + '. ' + escapeHtml(String(s.id || '—')),
      escapeHtml(pbTypeLabel(s.type)),
      escapeHtml(s.delay == null || s.delay === '' ? '—' : String(s.delay)),
      escapeHtml(s.next || s.goto || s.target || 'end')];
  });
  var body = '<div class="form-group"><label>Goal</label><div>' + escapeHtml(pbText(def.goal)) + '</div></div>' +
    '<div class="form-group"><label>Who it applies to</label><div>' + escapeHtml(pbText(def.audience_rule)) + '</div></div>' +
    '<div class="form-group"><label>Steps</label>' +
      (stepRows.length ? dataTable(['Step', 'What happens', 'Wait', 'Then go to'], stepRows, '') : '<p>No steps recorded.</p>') + '</div>' +
    '<div class="form-group"><label>Conditions that stop it</label><div>' +
      (stops.length ? stops.map(function (s) { return '<span class="badge badge-muted" style="margin-right:6px">' + escapeHtml(String(s)) + '</span>'; }).join('') : '—') +
      '</div></div>' +
    '<div class="form-group"><label>Versions</label><div>' +
      versions.map(function (v) {
        return 'v' + escapeHtml(String(v.version)) + (v.version === pb.current_version ? ' <span class="badge badge-success">current</span>' : '') +
          ' <span style="color:var(--text-secondary)">' + escapeHtml(v.created_at ? new Date(v.created_at).toLocaleString() : '') + '</span>';
      }).join(' · ') + '</div></div>' +
    '<div id="pbOut" data-ops="pb-result" style="margin-top:8px"></div>';
  showModal(pb.name || 'Playbook', body,
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary" id="pbSave">Save a new version</button>', true);
  var save = document.getElementById('pbSave');
  if (save) save.onclick = function () { pbEdit(pb, def); };
}

function pbTypeLabel(t) {
  return ({ send: 'Send a message', wait: 'Wait', condition: 'Check a condition',
    split_test: 'A/B test', end: 'End' })[t] || String(t || '—');
}

function pbEdit(pb, def) {
  var merged = {};
  Object.keys(def || {}).forEach(function (k) { merged[k] = def[k]; });
  merged.__name = '';           // the name is fixed for an existing playbook (the version is what changes)
  PB.editing = { id: pb.id, name: pb.name, steps: merged.steps, definition: def || {} };
  showModal('New version of ' + (pb.name || 'playbook'), pbBuilder(merged),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="pbSave">Save a new version</button>', true);
  var nameEl = document.getElementById('pbName');
  if (nameEl) { nameEl.value = pb.name || ''; nameEl.disabled = true; }
  pbWireBuilder();
}

document.addEventListener('click', function (ev) {
  var t = ev.target && ev.target.closest ? ev.target.closest('[data-pb-open]') : null;
  if (!t) return;
  ev.preventDefault();
  pbOpen(t.getAttribute('data-pb-open'));
});

TAB_RENDERERS['playbooks'] = pbShell;
TAB_LOADERS['playbooks'] = pbLoad;
