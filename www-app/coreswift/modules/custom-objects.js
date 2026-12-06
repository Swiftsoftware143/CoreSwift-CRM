/* CoreSwift console module: custom-objects
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ═══ CUSTOM OBJECTS (console screen for /api/objects/**) ═══════════════════════════════════════
// The no-code backend shipped with NO screen on either console: a workspace could define objects,
// fields and records only by hand with a token or through an agent's MCP tool. This is that screen —
// list, create, add a field, browse and edit records, and the two addresses an outside app needs.
const CO = { objects: [], slug: null, schema: null, records: [], total: 0, busy: false };
const CO_KINDS = [
  { id: 'text', label: 'Text' },
  { id: 'number', label: 'Number' },
  { id: 'bool', label: 'Yes / No' },
  { id: 'date', label: 'Date' },
  { id: 'enum', label: 'Choice list' },
  { id: 'json', label: 'JSON' }
];

TAB_RENDERERS['custom-objects'] = function () {
  return pageHeader('Custom Objects',
    'Your own data shapes — an object, the fields it holds, and its records. Everything here is also a REST endpoint and an MCP tool.',
    '<button class="btn btn-primary btn-sm" data-ops="co-new" onclick="coNewObject()">+ New object</button>') +
    '<div id="coWrap"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>';
};
TAB_LOADERS['custom-objects'] = async function () { await coLoad(); };

function coEsc(v) { return escapeHtml(v == null ? '' : String(v)); }
function coAttr(v) { return escapeHtmlAttr(v == null ? '' : String(v)); }

async function coLoad() {
  var wrap = document.getElementById('coWrap');
  if (!wrap) return;
  var r;
  try { r = await API.get('/objects'); }
  catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p>Your objects could not be read: ' + coEsc(e.message) + '</p></div></div>';
    return;
  }
  CO.objects = (r && r.objects) || [];
  var stillThere = CO.slug && CO.objects.some(function (o) { return o.slug === CO.slug; });
  if (!stillThere) CO.slug = CO.objects.length ? CO.objects[0].slug : null;
  if (CO.slug) { await coOpen(CO.slug); } else { CO.schema = null; CO.records = []; coPaint(); }
}

async function coOpen(slug) {
  CO.slug = slug;
  try {
    CO.schema = await API.get('/objects/' + encodeURIComponent(slug) + '/schema');
    var q = await API.get('/objects/' + encodeURIComponent(slug) + '/records?limit=50');
    CO.records = (q && q.records) || [];
    CO.total = (q && q.total) || CO.records.length;
  } catch (e) {
    CO.schema = null; CO.records = []; CO.total = 0;
    var w = document.getElementById('coWrap');
    if (w) w.innerHTML = '<div class="card"><div class="card-body"><p>That object could not be opened: ' + coEsc(e.message) + '</p></div></div>';
    return;
  }
  coPaint();
}

function coPaint() {
  var wrap = document.getElementById('coWrap');
  if (!wrap) return;
  var left;
  if (!CO.objects.length) {
    left = '<div class="empty-state" style="padding:22px 12px"><div class="empty-icon">🧱</div>' +
      '<h3>No objects yet</h3><p>Press <strong>New object</strong> to define one.</p></div>';
  } else {
    left = CO.objects.map(function (o) {
      var on = o.slug === CO.slug;
      return '<button type="button" class="nav-item' + (on ? ' active' : '') + '" style="padding:9px 12px;border-radius:8px" ' +
        'data-ops="co-open" onclick="coOpen(\'' + coAttr(o.slug) + '\')">' +
        '<span class="nav-icon">🧱</span>' +
        '<span class="nav-text">' + coEsc(o.name) + '<br><span class="form-hint">' + coEsc(o.slug) + '</span></span>' +
        '</button>';
    }).join('');
  }
  var html = '<div style="display:flex;gap:16px;align-items:flex-start;flex-wrap:wrap">' +
    '<div class="card" style="flex:0 1 260px;min-width:230px"><div class="card-header">Objects</div>' +
    '<div class="card-body" style="display:flex;flex-direction:column;gap:4px;padding:8px">' + left + '</div></div>' +
    '<div style="flex:1 1 520px;min-width:320px">' + (CO.schema ? coDetail() : '') + '</div></div>';
  wrap.innerHTML = html;
}

function coDetail() {
  var s = CO.schema || {};
  var obj = s.object || {};
  var fields = s.fields || [];
  var count = (typeof s.record_count === 'number') ? s.record_count : CO.total;

  var head = '<div class="card"><div class="card-header" style="display:flex;justify-content:space-between;align-items:center;gap:10px">' +
    '<span>' + coEsc(obj.name || obj.slug) + ' <span class="form-hint">/' + coEsc(obj.slug) + '</span></span>' +
    '<span style="display:flex;gap:8px">' +
    '<button class="btn btn-secondary btn-sm" data-ops="co-refresh" onclick="coOpen(\'' + coAttr(obj.slug) + '\')">↻ Reload</button>' +
    '<button class="btn btn-ghost btn-sm" data-ops="co-archive" onclick="coArchiveObject()">Archive</button>' +
    '</span></div>' +
    '<div class="card-body">' +
    '<p class="form-hint" style="margin:0 0 8px">' + count + ' record' + (count === 1 ? '' : 's') + '. Reach it from an app at <code>' +
    coEsc(s.rest_base || '') + '</code>, or from an agent through <code>' + coEsc((s.mcp && s.mcp.path) || '/api/mcp') + '</code>.</p>' +
    '</div></div>';

  var fieldRows = fields.length ? fields.map(function (f) {
    return '<tr><td>' + coEsc(f.label) + '</td><td><code>' + coEsc(f.key) + '</code></td>' +
      '<td>' + coEsc((CO_KINDS.filter(function (k) { return k.id === f.kind; })[0] || {}).label || f.kind) + '</td>' +
      '<td>' + (f.required ? 'Yes' : '—') + '</td>' +
      '<td>' + (f.unique ? 'Yes' : '—') + '</td>' +
      '<td style="text-align:right"><button class="btn btn-ghost btn-xs" data-ops="co-del-field" onclick="coArchiveField(\'' + coAttr(f.id) + '\')">Archive</button></td></tr>';
  }).join('') : '<tr><td colspan="6" style="color:var(--text-muted)">No fields yet — add one below and the record form builds itself.</td></tr>';

  var kindOpts = CO_KINDS.map(function (k) { return '<option value="' + k.id + '">' + k.label + '</option>'; }).join('');

  var fieldCard = '<div class="card" style="margin-top:14px"><div class="card-header">Fields</div>' +
    '<div class="card-body" style="padding:0">' +
    '<div class="table-wrap"><table><thead><tr><th>Label</th><th>Key</th><th>Type</th><th>Required</th><th>Unique</th><th></th></tr></thead>' +
    '<tbody>' + fieldRows + '</tbody></table></div></div>' +
    '<div class="card-footer" style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end">' +
    '<div class="form-group" style="margin:0;flex:1 1 130px"><label class="form-label" for="coFieldLabel">Label</label>' +
    '<input class="form-input" id="coFieldLabel" placeholder="Serial number"></div>' +
    '<div class="form-group" style="margin:0;flex:1 1 120px"><label class="form-label" for="coFieldKey">Key</label>' +
    '<input class="form-input" id="coFieldKey" placeholder="serial_no"></div>' +
    '<div class="form-group" style="margin:0;flex:0 1 130px"><label class="form-label" for="coFieldKind">Type</label>' +
    '<select class="form-input" id="coFieldKind" onchange="coKindChanged()">' + kindOpts + '</select></div>' +
    '<div class="form-group" style="margin:0;flex:0 1 130px"><label class="form-label" for="coFieldOptions">Choices (one per line)</label>' +
    '<input class="form-input" id="coFieldOptions" disabled placeholder="—"></div>' +
    '<label style="display:flex;gap:6px;align-items:center;padding-bottom:8px"><input type="checkbox" id="coFieldRequired"> Required</label>' +
    '<button class="btn btn-primary btn-sm" data-ops="co-add-field" onclick="coAddField()">Add field</button>' +
    '</div></div>';

  var recHead = fields.map(function (f) { return '<th>' + coEsc(f.label) + '</th>'; }).join('') + '<th>Added</th><th></th>';
  var recRows = CO.records.length ? CO.records.map(function (r) {
    var cells = fields.map(function (f) {
      var v = (r.data || {})[f.key];
      if (v === undefined || v === null || v === '') return '<td style="color:var(--text-muted)">—</td>';
      if (f.kind === 'bool') return '<td>' + (v ? 'Yes' : 'No') + '</td>';
      if (f.kind === 'json') return '<td><code>' + coEsc(JSON.stringify(v)) + '</code></td>';
      return '<td>' + coEsc(v) + '</td>';
    }).join('');
    return '<tr>' + cells + '<td>' + coEsc(String(r.created_at || '').replace('T', ' ').slice(0, 16)) + '</td>' +
      '<td style="text-align:right"><button class="btn btn-ghost btn-xs" data-ops="co-del-rec" onclick="coDeleteRecord(\'' + coAttr(r.id) + '\')">Delete</button></td></tr>';
  }).join('') : '<tr><td colspan="' + (fields.length + 2) + '" style="color:var(--text-muted)">No records yet.</td></tr>';

  var recCard = '<div class="card" style="margin-top:14px"><div class="card-header">Records' +
    (CO.total > CO.records.length ? ' <span class="form-hint">showing ' + CO.records.length + ' of ' + CO.total + '</span>' : '') +
    '</div><div class="card-body" style="padding:0">' +
    '<div class="table-wrap"><table><thead><tr>' + recHead + '</tr></thead><tbody>' + recRows + '</tbody></table></div></div>' +
    (fields.length ? '<div class="card-footer"><p class="form-hint" style="margin:0 0 8px">Add a record</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end">' + coRecordInputs(fields) +
      '<button class="btn btn-primary btn-sm" data-ops="co-add-rec" onclick="coAddRecord()">Add record</button>' +
      '</div></div>' : '') + '</div>';

  return head + fieldCard + recCard;
}

function coRecordInputs(fields) {
  return fields.map(function (f) {
    var id = 'coRec-' + f.key;
    var label = '<label class="form-label" for="' + coAttr(id) + '">' + coEsc(f.label) + (f.required ? ' *' : '') + '</label>';
    var box = 'flex:1 1 150px';
    if (f.kind === 'bool') {
      return '<label style="display:flex;gap:6px;align-items:center;padding-bottom:8px">' +
        '<input type="checkbox" id="' + coAttr(id) + '"> ' + coEsc(f.label) + '</label>';
    }
    if (f.kind === 'enum') {
      var opts = (f.options || []).map(function (o) { return '<option value="' + coAttr(o) + '">' + coEsc(o) + '</option>'; }).join('');
      return '<div class="form-group" style="margin:0;' + box + '">' + label +
        '<select class="form-input" id="' + coAttr(id) + '"><option value="">—</option>' + opts + '</select></div>';
    }
    var type = f.kind === 'number' ? 'number' : (f.kind === 'date' ? 'date' : 'text');
    var ph = f.kind === 'json' ? '{"any":"json"}' : '';
    return '<div class="form-group" style="margin:0;' + box + '">' + label +
      '<input class="form-input" id="' + coAttr(id) + '" type="' + type + '" placeholder="' + coAttr(ph) + '"></div>';
  }).join('');
}

function coKindChanged() {
  var k = document.getElementById('coFieldKind');
  var o = document.getElementById('coFieldOptions');
  if (o) { o.disabled = !k || k.value !== 'enum'; if (o.disabled) o.value = ''; }
}

// A creation control opens the console's own dialog, like every other screen (t_f621aa30). This used
// to ask in two browser prompt() boxes — inconsistent with the rest of the product, unlabelled, and
// silently doing nothing wherever a browser blocks prompts.
function coNewObject() {
  showModal('New custom object',
    '<p class="config-desc">An object is a list of records you define yourself — machines, properties, suppliers. ' +
    'Name it here; its fields come next.</p>' +
    '<div class="form-group"><label for="coNewSlug">Short name (letters, digits and underscores; starts with a letter)</label>' +
    '<input type="text" id="coNewSlug" placeholder="machines"></div>' +
    '<div class="form-group"><label for="coNewName">What the screen should call it</label>' +
    '<input type="text" id="coNewName" placeholder="Machines"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="coCreateObject()">Create object</button>');
  var el = document.getElementById('coNewSlug');
  if (el) el.focus();
}

function coCreateObject() {
  var slugEl = document.getElementById('coNewSlug');
  var nameEl = document.getElementById('coNewName');
  var slug = ((slugEl && slugEl.value) || '').trim();
  var name = ((nameEl && nameEl.value) || '').trim();
  if (!slug) { toast('Give the object a short name first.', 'error'); if (slugEl) slugEl.focus(); return; }
  if (!/^[A-Za-z][A-Za-z0-9_]*$/.test(slug)) {
    toast('The short name must start with a letter and use only letters, digits and underscores.', 'error');
    if (slugEl) slugEl.focus();
    return;
  }
  if (!name) name = slug;
  API.post('/objects', { slug: slug, name: name })
    .then(function (r) { closeModal(); toast('Object created', 'success'); CO.slug = (r && r.object && r.object.slug) || slug; return coLoad(); })
    .catch(function (e) { toast('Could not create that object: ' + e.message, 'error'); });
}

function coAddField() {
  var label = (document.getElementById('coFieldLabel').value || '').trim();
  var key = (document.getElementById('coFieldKey').value || '').trim();
  var kind = document.getElementById('coFieldKind').value;
  var required = document.getElementById('coFieldRequired').checked;
  var optionsRaw = (document.getElementById('coFieldOptions').value || '').trim();
  if (!key) { toast('A field needs a key', 'error'); return; }
  var body = { key: key, label: label || key, kind: kind, required: required };
  if (kind === 'enum') {
    var opts = optionsRaw.split('\n').map(function (s) { return s.trim(); }).filter(Boolean);
    if (!opts.length) { toast('A choice field needs at least one choice', 'error'); return; }
    body.options = opts;
  }
  API.post('/objects/' + encodeURIComponent(CO.slug) + '/fields', body)
    .then(function () { toast('Field added', 'success'); return coOpen(CO.slug); })
    .catch(function (e) { toast('Could not add that field: ' + e.message, 'error'); });
}

function coArchiveField(id) {
  if (!confirmThen('Archive this field? Its values stay on the existing records but stop appearing.')) return;
  API.del('/objects/' + encodeURIComponent(CO.slug) + '/fields/' + encodeURIComponent(id))
    .then(function () { toast('Field archived', 'success'); return coOpen(CO.slug); })
    .catch(function (e) { toast('Could not archive that field: ' + e.message, 'error'); });
}

function coAddRecord() {
  var fields = (CO.schema && CO.schema.fields) || [];
  var body = {};
  for (var i = 0; i < fields.length; i++) {
    var f = fields[i];
    var el = document.getElementById('coRec-' + f.key);
    if (!el) continue;
    if (f.kind === 'bool') body[f.key] = !!el.checked;
    else if (f.kind === 'number') { if (el.value !== '') body[f.key] = Number(el.value); }
    else if (f.kind === 'json') {
      if (el.value.trim() !== '') {
        try { body[f.key] = JSON.parse(el.value); }
        catch (err) { toast('"' + f.label + '" is not valid JSON: ' + err.message, 'error'); return; }
      }
    } else if (el.value !== '') body[f.key] = el.value;
  }
  if (!Object.keys(body).length) { toast('Fill in at least one field', 'error'); return; }
  API.post('/objects/' + encodeURIComponent(CO.slug) + '/records', body)
    .then(function () { toast('Record added', 'success'); return coOpen(CO.slug); })
    .catch(function (e) { toast('Could not add that record: ' + e.message, 'error'); });
}

function coDeleteRecord(id) {
  if (!confirmThen('Delete this record? This removes it for good.')) return;
  API.del('/objects/' + encodeURIComponent(CO.slug) + '/records/' + encodeURIComponent(id) + '?hard=true')
    .then(function () { toast('Record deleted', 'success'); return coOpen(CO.slug); })
    .catch(function (e) { toast('Could not delete that record: ' + e.message, 'error'); });
}

function coArchiveObject() {
  if (!confirmThen('Archive "' + CO.slug + '"? It disappears from every door; its records are kept.')) return;
  API.del('/objects/' + encodeURIComponent(CO.slug))
    .then(function () { toast('Object archived', 'success'); CO.slug = null; CO.schema = null; return coLoad(); })
    .catch(function (e) { toast('Could not archive that object: ' + e.message, 'error'); });
}