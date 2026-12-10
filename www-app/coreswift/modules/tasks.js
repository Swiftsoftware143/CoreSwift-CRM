/* CoreSwift console module: tasks
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

/* Inline guide content (fleet standard; the in-app counterpart of the guide page). One entry per
   console screen. This is a tabbed console that switches views in JS without moving the path or the
   hash, so switchTab() tells the widget which screen is open via window.inlineGuidePage(tabId). */
// ── TASKS (kanban t_97689541) ───────────────────────────────────────────────────────────────────
// The workspace's own task list. GET /api/tasks answers {tasks:[{...contact_name, contact_score,
// trigger_score}], open_count, overdue_count, generated_count}; POST /api/tasks adds one by hand;
// POST /api/tasks/:id/complete and /reopen move it; DELETE /api/tasks/:id removes it. The card at the
// top is the HOT-LEAD BAR (GET|PUT /api/scoring/lead-tasks): when a contact's score crosses it the
// scoring engine writes exactly one task, linked to the lead and stamped with the score that raised
// it — so a hot lead is a job instead of a number somebody has to notice.
const TASKS_STATE = { status: 'open' };

TAB_RENDERERS['tasks'] = function tasksRenderer() {
  const filters = ['open', 'done', 'all'].map(function (s) {
    const on = TASKS_STATE.status === s;
    return '<button class="btn btn-sm ' + (on ? 'btn-primary' : 'btn-ghost') + '" ' +
      'data-ops="task-filter-' + s + '" onclick="setTaskFilter(\'' + s + '\')">' +
      (s === 'open' ? 'Open' : (s === 'done' ? 'Done' : 'All')) + '</button>';
  }).join(' ');
  return pageHeader('Tasks',
    'Follow-ups this workspace owes — the ones the score engine raised, and the ones you add yourself',
    '<button class="btn btn-secondary btn-sm" onclick="loadTasksTab()">\uD83D\uDD04 Reload</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="showAddTaskModal()">+ New task</button>') +
    '<div style="margin-bottom:12px">' + filters + '</div>' +
    card('Hot-lead follow-ups', '<div id="leadTaskBar"><div class="loading-wrap">' +
      '<div class="spinner"></div> Loading the hot-lead bar...</div></div>') +
    '<br>' +
    '<div id="tasksTable"><div class="loading-wrap"><div class="spinner"></div> Loading tasks...</div></div>';
};

TAB_LOADERS['tasks'] = function () { loadTasksTab(); };

function setTaskFilter(status) {
  // switchTab re-runs the renderer AND the loader, so the pressed filter is the one painted.
  TASKS_STATE.status = status;
  switchTab('tasks');
}

function taskTile(label, value, accent) {
  const shown = (typeof value === 'number' && isFinite(value)) ? value : '\u2014';
  return '<div style="flex:1;min-width:150px;background:var(--bg-card);border:1px solid var(--border);' +
    'border-radius:10px;padding:12px 16px"><div style="font-size:12px;color:var(--text-muted);' +
    'text-transform:uppercase;letter-spacing:.04em">' + escapeHtml(label) + '</div>' +
    '<div style="font-size:22px;font-weight:700' + (accent ? ';color:var(--error)' : '') + '">' +
    escapeHtml(String(shown)) + '</div></div>';
}

async function loadTasksTab() {
  // The hot-lead bar is an INDEPENDENT card. It used to be loaded at the END of this function,
  // and the empty-list branch below returns early — so a workspace with no tasks was left showing
  // "Loading the hot-lead bar..." forever (measured on the live console, t_f621aa30). Load it first,
  // so no branch of the task list can strand it.
  loadLeadTaskBar();
  const el = document.getElementById('tasksTable');
  if (el) {
    try {
      const r = await API.get('/tasks?status=' + encodeURIComponent(TASKS_STATE.status) + '&limit=200');
      const rows = (r && Array.isArray(r.tasks)) ? r.tasks : [];
      const today = new Date().toISOString().slice(0, 10);
      const tiles = '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:14px">' +
        taskTile('Open', r && r.open_count, false) +
        taskTile('Overdue', r && r.overdue_count, !!(r && r.overdue_count > 0)) +
        taskTile('Raised by scoring', r && r.generated_count, false) + '</div>';
      if (!rows.length) {
        el.innerHTML = tiles + '<div class="empty-state"><div class="empty-icon">\u2705</div>' +
          '<h3>Nothing here</h3><p>' + (TASKS_STATE.status === 'open'
            ? 'Nothing is owed right now. A task appears the moment a lead crosses the hot-lead bar above, or when you add one.'
            : 'No task in this filter yet.') + '</p></div>';
        return;
      }
      const body = rows.map(function (t) {
        const title = escapeHtml(t.title || '');
        const notes = t.notes ? '<div class="config-desc">' + escapeHtml(String(t.notes).split('\n')[0]) + '</div>' : '';
        const lead = t.contact_id
          ? escapeHtml(t.contact_name || t.contact_email || 'linked lead') +
            (typeof t.contact_score === 'number' ? ' <span class="badge badge-success">score ' + t.contact_score + '</span>' : '')
          : '<span style="color:var(--text-muted)">\u2014</span>';
        let due = '\u2014';
        if (t.due_date) {
          due = escapeHtml(String(t.due_date));
          if (t.status === 'open' && String(t.due_date) < today) due += ' <span class="badge badge-error">overdue</span>';
        }
        const source = t.source === 'score_threshold'
          ? '<span class="badge badge-warning">lead score' + (typeof t.trigger_score === 'number' ? ' ' + t.trigger_score : '') + '</span>'
          : '<span class="badge badge-muted">manual</span>';
        const state = t.status === 'done' ? '<span class="badge badge-success">done</span>' : '<span class="badge badge-muted">open</span>';
        const action = t.status === 'done'
          ? '<button class="btn btn-ghost btn-xs" data-ops="task-reopen" onclick="reopenTask(\'' + escapeHtmlAttr(t.id) + '\')">Re-open</button>'
          : '<button class="btn btn-primary btn-xs" data-ops="task-complete" onclick="completeTask(\'' + escapeHtmlAttr(t.id) + '\')">Done</button>';
        const remove = ' <button class="btn btn-ghost btn-xs" data-ops="task-delete" onclick="deleteTask(\'' + escapeHtmlAttr(t.id) + '\')">\u2715</button>';
        return [title + notes, lead, due, source, state, action + remove];
      });
      el.innerHTML = tiles + dataTable(['Task', 'Lead', 'Due', 'Source', 'Status', ''], body,
        'No task in this filter yet.');
      // The nav count reads the same source, so it follows every complete / reopen / add / delete
      // this screen performs rather than going stale until the next reload.
      if (typeof refreshFollowupBadge === 'function') refreshFollowupBadge();
    } catch (e) {
      el.innerHTML = '<p style="color:var(--error)">Could not load the task list: ' +
        escapeHtml(planGateText(e)) + '</p>';
    }
  }
}

async function loadLeadTaskBar() {
  const el = document.getElementById('leadTaskBar');
  if (!el) return;
  try {
    const r = await API.get('/scoring/lead-tasks');
    const s = (r && r.settings) || {};
    const total = (r && r.generated_total) || 0;
    const openN = (r && r.generated_open) || 0;
    el.innerHTML = '<p style="color:var(--text-secondary);margin:0 0 12px">When a contact\'s score ' +
      'reaches this bar the scoring engine creates ONE follow-up task, linked to the lead and stamped ' +
      'with the score that raised it. This workspace has raised <b>' + escapeHtml(String(total)) +
      '</b> task' + (total === 1 ? '' : 's') + ' this way, <b>' + escapeHtml(String(openN)) + '</b> still open.</p>' +
      '<div style="display:flex;gap:16px;flex-wrap:wrap;align-items:flex-end">' +
        '<div class="form-group" style="margin:0"><label>Create tasks automatically</label>' +
          '<select id="ltEnabled"><option value="true"' + (s.enabled !== false ? ' selected' : '') + '>Yes</option>' +
          '<option value="false"' + (s.enabled === false ? ' selected' : '') + '>No</option></select></div>' +
        '<div class="form-group" style="margin:0"><label>Score that raises a task</label>' +
          '<input type="number" id="ltThreshold" min="1" max="100" style="width:110px" value="' +
          escapeHtmlAttr(String(typeof s.threshold === 'number' ? s.threshold : 70)) + '"></div>' +
        '<div class="form-group" style="margin:0"><label>Due in (days)</label>' +
          '<input type="number" id="ltDue" min="0" max="30" style="width:110px" value="' +
          escapeHtmlAttr(String(typeof s.due_in_days === 'number' ? s.due_in_days : 1)) + '"></div>' +
        '<button class="btn btn-primary btn-sm" id="ltSave" data-ops="lead-task-save" onclick="saveLeadTaskBar()">Save</button>' +
      '</div>' +
      '<p class="config-desc" style="margin:10px 0 0">The engine\'s own bands: interested up to 39, ' +
      'qualified 40\u201369, hot 70\u201389, sold 90 and above. The default bar is 70, the start of hot.</p>';
  } catch (e) {
    // A plan gate is not a failure (measured live 2026-12-10 on a Free workspace): this catch used to
    // paint the gate's own sentence in the ERROR colour as "Could not read the hot-lead bar: AI scoring
    // is not available on your current plan…", so the exact customer the upgrade path exists for was
    // told the screen was broken. Every other gated screen in this console answers a 402 with a plain
    // note and a way to the price list (modules/rules.js does it in a card), so the bar does the same;
    // only a real read failure keeps the red frame.
    if (e && e.planGate) {
      el.innerHTML = '<p style="color:var(--text-secondary);margin:0">\uD83D\uDD12 ' +
        escapeHtml(planGateText(e)) + '</p>' +
        '<p style="color:var(--text-secondary);font-size:13px;margin:8px 0 0">Follow-ups you add ' +
        'yourself keep working on every plan \u2014 this bar only decides when the scoring engine ' +
        'raises one automatically.</p>' +
        '<button class="btn btn-primary btn-sm" style="margin-top:10px" onclick="openUpgradeModal()">See plans</button>';
    } else {
      el.innerHTML = '<p style="color:var(--error)">Could not read the hot-lead bar: ' +
        escapeHtml(planGateText(e)) + '</p>';
    }
  }
}

async function saveLeadTaskBar() {
  const btn = document.getElementById('ltSave');
  const enabled = ((document.getElementById('ltEnabled') || {}).value || 'true') === 'true';
  const threshold = parseInt(((document.getElementById('ltThreshold') || {}).value || ''), 10);
  const due = parseInt(((document.getElementById('ltDue') || {}).value || ''), 10);
  if (!isFinite(threshold) || threshold < 1 || threshold > 100) { toast('The score must be between 1 and 100', 'error'); return; }
  if (!isFinite(due) || due < 0 || due > 30) { toast('The due-in days must be between 0 and 30', 'error'); return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Saving...'; }
  try {
    await API.put('/scoring/lead-tasks', { enabled: enabled, threshold: threshold, due_in_days: due });
    toast('Hot-lead bar saved', 'success');
    await loadLeadTaskBar();
  } catch (e) {
    toast('Could not save the bar: ' + planGateText(e), 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Save'; }
  }
}

async function completeTask(id) {
  try {
    await API.post('/tasks/' + encodeURIComponent(id) + '/complete', {});
    toast('Task done', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not complete that task: ' + planGateText(e), 'error'); }
}

async function reopenTask(id) {
  try {
    await API.post('/tasks/' + encodeURIComponent(id) + '/reopen', {});
    toast('Task re-opened', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not re-open that task: ' + planGateText(e), 'error'); }
}

async function deleteTask(id) {
  if (!confirmThen('Delete this task? It is removed from the list; the lead and its score are untouched.')) return;
  try {
    await API.del('/tasks/' + encodeURIComponent(id));
    toast('Task deleted', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not delete that task: ' + planGateText(e), 'error'); }
}

function showAddTaskModal() {
  showModal('New task',
    '<div class="form-group"><label>What needs doing</label>' +
      '<input type="text" id="ntTitle" placeholder="Call about the quote" maxlength="200"></div>' +
    '<div class="form-group"><label>Due date</label><input type="date" id="ntDue"></div>' +
    '<div class="form-group"><label>Lead (optional)</label>' +
      '<select id="ntContact"><option value="">No lead</option></select>' +
      '<div class="config-desc">Links the task to a contact so the follow-up sits beside the lead.</div></div>' +
    '<div class="form-group"><label>Notes (optional)</label><textarea id="ntNotes" rows="3" maxlength="4000"></textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="ntSave" onclick="createTaskFromModal()">Add task</button>');
  // The lead picker is the workspace's own contacts, newest first — the same route the Contacts tab
  // lists from. A failure leaves "No lead" and does not block adding the task.
  API.get('/contacts?per_page=200').then(function (r) {
    const sel = document.getElementById('ntContact');
    if (!sel) return;
    const list = (r && Array.isArray(r.contacts)) ? r.contacts : [];
    sel.innerHTML = '<option value="">No lead</option>' + list.map(function (c) {
      const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || 'Contact';
      return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(name) +
        (c.email ? ' \u2014 ' + escapeHtml(c.email) : '') + '</option>';
    }).join('');
  }).catch(function () {});
}

async function createTaskFromModal() {
  const title = ((document.getElementById('ntTitle') || {}).value || '').trim();
  const due = ((document.getElementById('ntDue') || {}).value || '').trim();
  const contact = ((document.getElementById('ntContact') || {}).value || '').trim();
  const notes = ((document.getElementById('ntNotes') || {}).value || '').trim();
  if (!title) { toast('A title is required', 'error'); return; }
  const btn = document.getElementById('ntSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Adding...'; }
  try {
    const body = { title: title };
    if (due) body.due_date = due;
    if (contact) body.contact_id = contact;
    if (notes) body.notes = notes;
    await API.post('/tasks', body);
    closeModal();
    toast('Task added', 'success');
    loadTasksTab();
  } catch (e) {
    toast('Could not add that task: ' + planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Add task'; }
  }
}