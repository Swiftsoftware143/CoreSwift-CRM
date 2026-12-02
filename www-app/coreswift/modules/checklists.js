/* CoreSwift console module: checklists
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- CHECKLISTS
let CK_CONTACTS = [];
function checklistsShell() {
  return pageHeader('Checklists', 'Templates and running checklist instances',
    '<button class="btn btn-primary btn-sm" onclick="ckNewTemplate()">+ New Template</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="ckStartInstance()">▶ Start on a contact</button>') +
  '<div id="ckContent"><div class="loading-wrap"><div class="spinner"></div> Loading checklists...</div></div>';
}
async function loadChecklistsTab() {
  const el = document.getElementById('ckContent');
  if (!el) return;
  try {
    const tpls = famList(await API.get('/checklists/templates'), 'templates');
    const insts = famList(await API.get('/checklists/instances'), 'instances');
    try { CK_CONTACTS = famList(await API.get('/contacts'), 'contacts'); } catch (_) {}
    let h = card('Templates',
      dataTable(['Name', 'Trigger', 'Stages', 'Days/stage', 'Active', 'Actions'],
        tpls.map(function (t) {
          return [fh(t.name), fh(t.trigger_type), t.stage_count, t.days_per_stage,
            t.is_active === false ? '<span class="badge badge-muted">off</span>' : '<span class="badge badge-success">active</span>',
            '<button class="btn btn-ghost btn-xs" onclick="ckDeleteTemplate(\'' + t.id + '\')">Delete</button>'];
        }), 'No checklist templates yet.'), '');
    h += '<br>' + card('Instances',
      dataTable(['Entity', 'Stage', 'Completed', 'Started', 'Actions'],
        insts.map(function (i) {
          return [fh(i.entity_type) + ' ' + String(i.entity_id || '').slice(0, 8),
            i.current_stage, i.completed ? 'yes' : 'no',
            i.started_at ? new Date(i.started_at).toLocaleDateString() : '—',
            '<button class="btn btn-secondary btn-xs" onclick="ckAdvance(\'' + i.id + '\',' + (i.current_stage || 0) + ')">Advance</button>' +
            '<button class="btn btn-ghost btn-xs" data-ck-open="' + escapeHtmlAttr(String(i.id)) + '">Open</button>'];
        }), 'No checklist instances are running.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Checklists', e); }
}
// GET /api/checklists/instances/:id — the running checklist, stage by stage. The list showed four
// columns and could advance a stage; the progress rows (what this run has actually done) had no screen.
async function ckOpenInstance(id) {
  if (!id) { toast('That instance has no id', 'error'); return; }
  let d = null;
  try { d = await API.get('/checklists/instances/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not open it: ' + ((e && e.message) || e), 'error'); return; }
  const inst = (d && d.instance) || {};
  const prog = (d && Array.isArray(d.progress)) ? d.progress : [];
  const rows = prog.map(function (p) {
        return [escapeHtml(String(p.stage_order)), escapeHtml(String(p.label || p.name || '')),
          p.completed_at ? '<span class="badge badge-success">done</span>' : '<span class="badge badge-muted">open</span>',
          p.completed_at ? escapeHtml(new Date(p.completed_at).toLocaleString()) : '—'];
      });
  showModal('Checklist run',
    '<div class="form-group"><label>Started</label><div>' + escapeHtml(inst.started_at ? new Date(inst.started_at).toLocaleString() : '—') +
      ' · stage ' + escapeHtml(String(inst.current_stage == null ? '—' : inst.current_stage)) + (inst.completed ? ' · completed' : '') + '</div></div>' +
    (rows.length ? dataTable(['Stage', 'Step', 'State', 'Done'], rows, '') : '<p style="color:var(--text-secondary)">This run has no recorded steps yet.</p>'),
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
}

document.addEventListener('click', function (ev) {
  const t = ev.target && ev.target.closest ? ev.target.closest('[data-ck-open]') : null;
  if (!t) return;
  ev.preventDefault();
  ckOpenInstance(t.getAttribute('data-ck-open'));
});

function ckNewTemplate() {
  showModal('New Checklist Template',
    '<div class="form-group"><label>Name</label><input type="text" id="ckName" placeholder="Client onboarding"></div>' +
    '<div class="form-group"><label>Description</label><input type="text" id="ckDesc"></div>' +
    '<div class="form-group"><label>Trigger type</label><select id="ckTrigger">' +
      '<option value="manual">Manual</option><option value="deal_created">Deal created</option>' +
      '<option value="contact_created">Contact created</option></select></div>' +
    '<div class="form-group"><label>Stages</label><input type="number" id="ckStages" value="3" min="1"></div>' +
    '<div class="form-group"><label>Days per stage</label><input type="number" id="ckDays" value="2" min="1"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="ckCreateTemplate()">Create</button>');
}
async function ckCreateTemplate() {
  const name = (document.getElementById('ckName').value || '').trim();
  if (!name) { toast('Template name is required', 'error'); return; }
  try {
    await API.post('/checklists/templates', {
      name: name,
      description: (document.getElementById('ckDesc').value || '').trim() || null,
      trigger_type: document.getElementById('ckTrigger').value,
      stage_count: parseInt(document.getElementById('ckStages').value, 10) || 1,
      days_per_stage: parseInt(document.getElementById('ckDays').value, 10) || 1
    });
    closeModal(); toast('Template created', 'success'); loadChecklistsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function ckDeleteTemplate(id) {
  confirmThen('Delete this template?', function () {
    API.del('/checklists/templates/' + id)
      .then(function () { toast('Template deleted', 'success'); loadChecklistsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
function ckStartInstance() {
  const opts = CK_CONTACTS.length ? CK_CONTACTS.slice(0, 300).map(function (c) {
    const nm = c.name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
    return '<option value="' + c.id + '">' + escapeHtml(nm) + '</option>';
  }).join('') : '<option value="">No contacts available</option>';
  showModal('Start a Checklist',
    '<p class="config-desc">Starts the newest active template of this account on the chosen contact ' +
    '(POST /api/checklists/instances/start/contact/:id).</p>' +
    '<div class="form-group"><label>Contact</label><select id="ckContact">' + opts + '</select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="ckStartSubmit()">Start</button>');
}
async function ckStartSubmit() {
  const cid = document.getElementById('ckContact').value;
  if (!cid) { toast('No contact selected', 'error'); return; }
  try {
    await API.post('/checklists/instances/start/contact/' + cid, {});
    closeModal(); toast('Checklist started', 'success'); loadChecklistsTab();
  } catch (e) { toast('Start failed: ' + e.message, 'error'); }
}
async function ckAdvance(instanceId, currentStage) {
  try {
    await API.patch('/checklists/instances/' + instanceId + '/progress', {
      stage_order: (currentStage || 0) + 1, completed: true
    });
    toast('Checklist advanced', 'success'); loadChecklistsTab();
  } catch (e) { toast('Advance failed: ' + e.message, 'error'); }
}

TAB_RENDERERS['checklists'] = checklistsShell;
TAB_LOADERS['checklists'] = loadChecklistsTab;