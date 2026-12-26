/* CoreSwift console module: Templates + event inbox (kanban t_cf475ea4)
 *
 * ONE own tab, reached from the Marketing menu and from the Automation screen:
 *   • the TEMPLATE LIBRARY — categories are ROWS (renamable), 27 lifecycle sequences with stable
 *     codes (MKT-01…), names/categories/steps editable, a plan badge and "X of Y used";
 *   • the EVENT INBOX — the three doors (snippet, native integration, server-side API), a test
 *     button for each, and the 50 most recent canonical events.
 *
 * Nothing on this screen activates a sequence: an install creates a DRAFT and says so.
 *
 * Vertical packs (Muse 9623/9631): each pack is a category row (HVAC, Plumbing, Dental …) holding
 * eight lifecycle templates. A step says whether it goes by EMAIL or TEXT (SMS); an SMS step has no
 * subject and 480 characters at most. Merge fields are shown beside the editor and any field the
 * app cannot fill is called out — it blocks activation there. Clone makes an editable copy; the
 * pack's plan rank decides which plan may install it.
 */

var TPL = { data: null, events: null, doors: null, busy: false };

function tplErr(msg) {
  return '<div class="card"><div class="card-body"><p style="color:var(--text-secondary);margin:0">' +
    escapeHtml(msg || 'That did not work just now. Nothing was changed — try again.') + '</p></div></div>';
}

function tplPlanBadge(rank) {
  var names = ['Free', 'Starter', 'Professional', 'Enterprise'];
  var name = names[rank] || 'Free';
  var cls = rank > 0 ? 'badge-success' : 'badge-muted';
  return '<span class="badge ' + cls + '">' + escapeHtml(name) + '</span>';
}

TAB_RENDERERS['templates'] = function () {
  return pageHeader('Templates',
    'Your lifecycle library from first touch to win-back — installed as drafts, never armed for you',
    '<button class="btn btn-secondary btn-sm" onclick="tplLoad()">Refresh</button> ' +
    '<button class="btn btn-ghost btn-sm" onclick="tplRefreshCatalogue(this)">Add new packs</button>') +
    '<div id="tplCapacity"></div>' +
    '<div id="tplLibrary"><div class="loading-wrap"><div class="spinner"></div> Loading templates...</div></div>' +
    '<br>' +
    '<div id="tplInbox"><div class="loading-wrap"><div class="spinner"></div> Loading the event inbox...</div></div>';
};

TAB_LOADERS['templates'] = async function () {
  await tplLoad();
};

async function tplLoad() {
  var lib = document.getElementById('tplLibrary');
  if (!lib) return;
  try {
    TPL.data = await API.get('/templates');
  } catch (e) {
    lib.innerHTML = tplErr('We could not load the template library. ' + ((e && e.message) || ''));
    return;
  }
  tplRenderCapacity();
  tplRenderLibrary();
  try { TPL.events = await API.get('/sequence-events'); } catch (e) { TPL.events = null; }
  try { TPL.doors = await API.get('/sequence-events/doors'); } catch (e) { TPL.doors = null; }
  tplRenderInbox();
}

function tplRenderCapacity() {
  var el = document.getElementById('tplCapacity');
  if (!el || !TPL.data) return;
  var cap = TPL.data.capacity || {};
  var used = cap.used || 0, limit = cap.limit || 0;
  var pct = limit > 0 ? Math.min(100, Math.round(used / limit * 100)) : 0;
  el.innerHTML = card('Your plan: ' + escapeHtml(cap.plan_label || 'Free'),
    '<p style="margin:0 0 8px;color:var(--text-secondary)">' + used + ' of ' + limit +
      ' sequences used. Paused and archived sequences do not count.</p>' +
      '<div style="background:var(--bg-secondary);border-radius:6px;height:8px;overflow:hidden">' +
      '<div style="height:8px;width:' + pct + '%;background:var(--accent,#4f46e5)"></div></div>',
    '<button class="btn btn-ghost btn-sm" onclick="tplAddCategory()">+ Category</button>',
    'tplCapacityCard');
}

function tplRenderLibrary() {
  var el = document.getElementById('tplLibrary');
  if (!el || !TPL.data) return;
  var cats = TPL.data.categories || [];
  var h = '';
  if (!cats.length) {
    el.innerHTML = tplErr('No templates yet — refresh the page and the library will be seeded.');
    return;
  }
  cats.forEach(function (cat) {
    var rows = (cat.templates || []).map(function (t) {
      var actions = '';
      if (t.installed_campaign_id) {
        actions = '<span class="badge badge-success">Installed</span>';
      } else {
        actions = '<button class="btn btn-primary btn-sm" onclick="tplInstall(\'' + t.id + '\',this)">Install</button>';
      }
      actions += ' <button class="btn btn-ghost btn-sm" onclick="tplEdit(\'' + t.id + '\')">Edit</button>';
      actions += ' <button class="btn btn-ghost btn-sm" onclick="tplClone(\'' + t.id + '\',this)">Clone</button>';
      return [
        '<strong>' + escapeHtml(t.code) + '</strong>',
        '<div>' + escapeHtml(t.name) + '<br><small style="color:var(--text-secondary)">' +
          escapeHtml(t.goal || '') + '</small></div>',
        tplPlanBadge(t.min_plan_rank),
        String(t.step_count || 0) + ' ' + tplChannelMix(t.steps),
        actions,
      ];
    });
    var head = '<div style="display:flex;align-items:center;justify-content:space-between;gap:8px">' +
      '<strong>' + escapeHtml(cat.name) + '</strong>' +
      (cat.id ? '<span><span class="badge badge-muted">Pack: ' + escapeHtml(cat.plan_label || 'Free') +
        '</span> <button class="btn btn-ghost btn-sm" onclick="tplRenameCategory(\'' + cat.id + '\',\'' +
        escapeHtmlAttr(cat.name) + '\',' + (cat.min_plan_rank || 0) + ')">Rename / plan</button></span>' : '') +
      '</div>';
    h += card(head, dataTable(['Code', 'Template', 'Plan', 'Steps', ''], rows,
      'No templates in this category.'), '', 'tplCat-' + (cat.id || 'none'));
    h += '<br>';
  });
  el.innerHTML = h;
}

async function tplInstall(id, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Installing...'; }
  try {
    var res = await API.post('/templates/' + id + '/install', {});
    toast((res && res.message) || 'Installed as a draft. Nothing is sent until you activate it.', 'success');
    tplLoad();
  } catch (e) {
    toast('Could not install this template: ' + ((e && e.message) || e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Install'; }
  }
}

function tplChannelMix(steps) {
  var em = 0, sm = 0;
  (steps || []).forEach(function (s) {
    if (s && s.channel === 'sms') sm++; else em++;
  });
  var parts = [];
  if (em) parts.push(em + ' email');
  if (sm) parts.push(sm + ' text');
  return parts.length ? '<br><small style="color:var(--text-secondary)">' + parts.join(' + ') + '</small>' : '';
}

function tplChannelBadge(ch) {
  return ch === 'sms'
    ? '<span class="badge badge-muted">Text (SMS)</span>'
    : '<span class="badge badge-muted">Email</span>';
}

async function tplClone(id, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Cloning...'; }
  try {
    var res = await API.post('/templates/' + id + '/clone', {});
    toast((res && res.message) || 'Cloned as an editable draft.', 'success');
    tplLoad();
  } catch (e) {
    toast('Could not clone this template: ' + ((e && e.message) || e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Clone'; }
  }
}

async function tplRefreshCatalogue(btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Checking...'; }
  try {
    var res = await API.post('/templates/catalogue/refresh', {});
    toast((res && res.message) || 'Library is up to date.', 'success');
    tplLoad();
  } catch (e) {
    toast('Could not refresh the library: ' + ((e && e.message) || e), 'error');
  }
  if (btn) { btn.disabled = false; btn.textContent = 'Add new packs'; }
}

function tplFind(id) {
  var cats = (TPL.data && TPL.data.categories) || [];
  for (var i = 0; i < cats.length; i++) {
    var list = cats[i].templates || [];
    for (var j = 0; j < list.length; j++) if (list[j].id === id) return list[j];
  }
  return null;
}

function tplStepRow(step) {
  step = step || { subject: '', body: '', delay_days: 0, channel: 'email' };
  var ch = step.channel === 'sms' ? 'sms' : 'email';
  return '<div class="tpl-step" style="border:1px solid var(--border);border-radius:6px;padding:10px;margin-bottom:10px">' +
    '<div class="form-group" style="margin-bottom:6px"><label>Channel</label>' +
    '<select class="tpl-chan">' +
    '<option value="email"' + (ch === 'email' ? ' selected' : '') + '>Email</option>' +
    '<option value="sms"' + (ch === 'sms' ? ' selected' : '') + '>Text message (SMS)</option>' +
    '</select></div>' +
    '<div class="form-group" style="margin-bottom:6px"><label>Subject (email only)</label>' +
    '<input class="tpl-subj" type="text" value="' + escapeHtmlAttr(step.subject || '') + '"></div>' +
    '<div class="form-group" style="margin-bottom:6px"><label>Body</label>' +
    '<textarea class="tpl-body" rows="4">' + escapeHtml(step.body || '') + '</textarea>' +
    '<small style="color:var(--text-secondary)">A text message uses the body as the text (480 characters max) and ignores the subject.</small></div>' +
    '<div style="display:flex;gap:10px;align-items:flex-end">' +
    '<div class="form-group" style="margin:0;flex:1"><label>Send after (days)</label>' +
    '<input class="tpl-delay" type="number" min="0" max="365" value="' + (step.delay_days || 0) + '"></div>' +
    '<button class="btn btn-ghost btn-sm" onclick="this.closest(\'.tpl-step\').remove()">Remove</button>' +
    '</div></div>';
}

function tplAddStepRow() {
  var wrap = document.getElementById('tplSteps');
  if (wrap) wrap.insertAdjacentHTML('beforeend', tplStepRow(null));
}

function tplEdit(id) {
  var t = tplFind(id);
  if (!t) return;
  var cats = (TPL.data && TPL.data.categories) || [];
  var opts = cats.filter(function (c) { return c.id; }).map(function (c) {
    return '<option value="' + c.id + '"' + (c.id === t.category_id ? ' selected' : '') + '>' +
      escapeHtml(c.name) + '</option>';
  }).join('');
  var steps = (t.steps || []).map(tplStepRow).join('');
  var fields = [];
  (t.steps || []).forEach(function (s) {
    var text = (s.subject || '') + ' ' + (s.body || '');
    var re = /\{\{([a-zA-Z0-9_.]+)\}\}/g, m;
    while ((m = re.exec(text))) { if (fields.indexOf(m[1]) < 0) fields.push(m[1]); }
  });
  var fieldHint = fields.length
    ? fields.map(function (f) { return '<code>{{' + escapeHtml(f) + '}}</code>'; }).join(' ')
    : '<em>none yet — type a field like {{contact.first_name}}</em>';
  showModal('Edit ' + t.code,
    '<div class="form-group"><label>Name</label><input id="tplName" type="text" value="' +
      escapeHtmlAttr(t.name) + '"></div>' +
    '<div class="form-group"><label>Category</label><select id="tplCategory">' + opts + '</select></div>' +
    '<div class="form-group"><label>Goal</label><input id="tplGoal" type="text" value="' +
      escapeHtmlAttr(t.goal || '') + '"></div>' +
    '<div class="form-group"><label>Steps</label><div id="tplSteps">' + steps + '</div>' +
    '<button class="btn btn-ghost btn-sm" onclick="tplAddStepRow()">+ Add step</button></div>' +
    '<p style="color:var(--text-secondary);font-size:.85rem;margin:0 0 8px">Merge fields in this ' +
      'template: ' + fieldHint + '. They are plain text you can edit anywhere in the body; a field ' +
      'the app cannot fill blocks activation and is named there.</p>' +
    '<p style="color:var(--text-secondary);font-size:.85rem;margin:0">The code ' + escapeHtml(t.code) +
      ' never changes. A [AMBER: …] field stays unresolved until you replace it, and it blocks activation.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tplSave(\'' + id + '\')">Save</button>',
    true);
}

async function tplSave(id) {
  var steps = [];
  var rows = document.querySelectorAll('#tplSteps .tpl-step');
  for (var i = 0; i < rows.length; i++) {
    steps.push({
      channel: rows[i].querySelector('.tpl-chan').value,
      subject: rows[i].querySelector('.tpl-subj').value,
      body: rows[i].querySelector('.tpl-body').value,
      delay_days: parseInt(rows[i].querySelector('.tpl-delay').value, 10) || 0,
    });
  }
  var payload = {
    name: (document.getElementById('tplName') || {}).value,
    category_id: (document.getElementById('tplCategory') || {}).value || null,
    goal: (document.getElementById('tplGoal') || {}).value,
    steps: steps,
  };
  try {
    await API.patch('/templates/' + id, payload);
    closeModal();
    toast('Template saved', 'success');
    tplLoad();
  } catch (e) {
    toast('Could not save the template: ' + ((e && e.message) || e), 'error');
  }
}

function tplAddCategory() {
  showModal('New category',
    '<div class="form-group"><label>Name</label><input id="tplCatName" type="text" placeholder="e.g. Trades"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tplCreateCategory()">Add</button>');
}

async function tplCreateCategory() {
  var name = ((document.getElementById('tplCatName') || {}).value || '').trim();
  if (!name) { toast('A category needs a name', 'error'); return; }
  try {
    await API.post('/templates/categories', { name: name });
    closeModal();
    toast('Category added', 'success');
    tplLoad();
  } catch (e) { toast('Could not add the category: ' + ((e && e.message) || e), 'error'); }
}

function tplRenameCategory(id, name, rank) {
  var plans = ['Free', 'Starter', 'Professional', 'Enterprise'];
  var opts = plans.map(function (p, i) {
    return '<option value="' + i + '"' + ((rank || 0) === i ? ' selected' : '') + '>' + p + '</option>';
  }).join('');
  showModal('Rename / plan for this pack',
    '<div class="form-group"><label>Name</label><input id="tplCatName" type="text" value="' +
      escapeHtmlAttr(name) + '"></div>' +
    '<div class="form-group"><label>Lowest plan that may install this pack</label>' +
    '<select id="tplCatRank">' + opts + '</select>' +
    '<small style="color:var(--text-secondary)">A pack assigned to a higher plan cannot be installed ' +
      'by a workspace on a lower plan — the refusal names the plan.</small></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tplSaveCategory(\'' + id + '\')">Save</button>');
}

async function tplSaveCategory(id) {
  var name = ((document.getElementById('tplCatName') || {}).value || '').trim();
  if (!name) { toast('A category needs a name', 'error'); return; }
  var rank = parseInt((document.getElementById('tplCatRank') || {}).value, 10) || 0;
  try {
    await API.patch('/templates/categories/' + id, { name: name, min_plan_rank: rank });
    closeModal();
    toast('Pack saved', 'success');
    tplLoad();
  } catch (e) { toast('Could not save the category: ' + ((e && e.message) || e), 'error'); }
}

// ── EVENT INBOX ─────────────────────────────────────────────────────────────────────────────

function tplRenderInbox() {
  var el = document.getElementById('tplInbox');
  if (!el) return;
  var d = TPL.doors || {};
  var events = (TPL.events && TPL.events.events) || [];
  var counts = (TPL.events && TPL.events.by_door) || {};
  var rows = events.map(function (ev) {
    return [
      '<span class="badge ' + (ev.door === 'snippet' ? 'badge-success' : 'badge-muted') + '">' +
        escapeHtml(ev.door) + '</span>',
      '<strong>' + escapeHtml(ev.event) + '</strong>',
      escapeHtml(ev.email || (ev.contact_id ? 'contact ' + ev.contact_id : '—')),
      escapeHtml(ev.handled || 'recorded'),
      ev.received_at ? new Date(ev.received_at).toLocaleString() : '—',
    ];
  });
  var body = '';
  body += '<div class="grid-2" style="margin-bottom:12px">';
  body += '<div style="background:var(--bg-secondary);padding:12px;border-radius:6px">' +
    '<strong>1. Paste-in snippet</strong>' +
    '<p style="color:var(--text-secondary);margin:6px 0">Add this to your site once. Any element with a ' +
    '<code>data-cs-event</code> attribute reports a click.</p>' +
    '<pre style="white-space:pre-wrap;font-size:.75rem;margin:0">' +
      escapeHtml(d.snippet || 'Loading…') + '</pre>' +
    '<p style="margin:8px 0 0;font-size:.8rem">Events seen: ' + (counts.snippet || 0) + '</p></div>';
  body += '<div style="background:var(--bg-secondary);padding:12px;border-radius:6px">' +
    '<strong>2. Native integration</strong>' +
    '<p style="color:var(--text-secondary);margin:6px 0">Send a provider-shaped event; it is mapped to ' +
    'the canonical vocabulary (order paid → purchase, cart → cart.abandoned…).</p>' +
    '<pre style="white-space:pre-wrap;font-size:.75rem;margin:0">' +
      escapeHtml(d.native ? (d.native.method + ' ' + d.native.url) : 'Loading…') + '</pre>' +
    '<p style="margin:8px 0 0;font-size:.8rem">Events seen: ' + (counts.native || 0) + '</p></div>';
  body += '</div>';
  body += '<div style="background:var(--bg-secondary);padding:12px;border-radius:6px;margin-bottom:12px">' +
    '<strong>3. Server-side API</strong>' +
    '<p style="color:var(--text-secondary);margin:6px 0">POST a JSON event with your API key and an ' +
    '<code>Idempotency-Key</code> — a retry writes nothing twice.</p>' +
    '<pre style="white-space:pre-wrap;font-size:.75rem;margin:0">' +
      escapeHtml(d.server ? (d.server.method + ' ' + d.server.url + '\n' + JSON.stringify(d.server.body || {}, null, 2)) : 'Loading…') +
    '</pre>' +
    '<p style="margin:8px 0 0;font-size:.8rem">Events seen: ' + (counts.server || 0) + '</p></div>';
  body += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:12px">' +
    '<button class="btn btn-secondary btn-sm" onclick="tplTestDoor(\'snippet\',this)">Test snippet door</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="tplTestDoor(\'native\',this)">Test native door</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="tplTestDoor(\'server\',this)">Test server door</button>' +
    '</div>';
  body += dataTable(['Door', 'Event', 'Person', 'Handled', 'When'], rows,
    'No events yet. Paste the snippet, or press a test button to see a door light up.');
  el.innerHTML = card('Event inbox — three doors, one event', body, '', 'tplInboxCard');
}

async function tplTestDoor(door, btn) {
  if (btn) btn.disabled = true;
  try {
    await API.post('/sequence-events/test', { door: door });
    toast('The ' + door + ' door wrote an event', 'success');
    TPL.events = await API.get('/sequence-events');
    tplRenderInbox();
  } catch (e) {
    toast('Could not test the ' + door + ' door: ' + ((e && e.message) || e), 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}
