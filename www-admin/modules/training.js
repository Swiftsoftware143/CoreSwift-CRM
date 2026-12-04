/* CoreSwift admin console module: training library
 * The OPERATOR half of the training library (kanban t_98a8cc86). The customer catalogue is content:
 * a row in training_videos naming an object in the private bucket sws-training-coreswift. Until this
 * screen existed those rows had to be written with psql, and object_key is exactly the field that is
 * easy to get wrong (bucket name in the key, a leading slash, a typo) — the mistake then showed up
 * as a video a paying customer could not play.
 *
 * This screen reads the bucket itself and turns an object into a catalogue row:
 *   GET   /api/v1/admin/training/objects       the bucket + the catalogue + rows whose object is gone
 *   POST  /api/v1/admin/training/videos        one row for ONE object that is really in the bucket
 *   PATCH /api/v1/admin/training/videos/:id    title, description, length, order, published
 *
 * There is no delete: a lesson is retired with Published unticked, so a customer's progress and the
 * mint log keep their rows.
 */

var TA_STATE = { data: null };

function trainingAdminShell() {
  return pageHeader('Training library', 'The private video bucket behind the customer Training tab — add a lesson with one press, never a hand-written object key') +
    '<div id="taContent"><div class="loading-wrap"><span class="muted">Reading the bucket…</span></div></div>';
}

function taSize(bytes) {
  var n = Number(bytes) || 0;
  if (n >= 1073741824) return (n / 1073741824).toFixed(1) + ' GB';
  if (n >= 1048576) return (n / 1048576).toFixed(1) + ' MB';
  if (n >= 1024) return Math.round(n / 1024) + ' KB';
  return n + ' B';
}

function taMinutes(seconds) {
  var s = Number(seconds) || 0;
  return s > 0 ? (s / 60).toFixed(1).replace(/\.0$/, '') : '';
}

async function loadTrainingAdminTab() {
  var el = document.getElementById('taContent');
  if (!el) return;
  try {
    TA_STATE.data = await API.get('/v1/admin/training/objects');
    taRender();
  } catch (e) {
    el.innerHTML = card('Training library', '<p>' + escapeHtml(e.message) + '</p>' +
      '<button class="btn btn-primary" onclick="loadTrainingAdminTab()">Try again</button>');
  }
}

function taRender() {
  var el = document.getElementById('taContent');
  var d = TA_STATE.data;
  if (!el || !d) return;
  var objects = d.objects || [];
  var catalogue = d.catalogue || [];
  var missing = d.missing_objects || [];
  var videos = objects.filter(function (o) { return o.is_video; });
  var free = videos.filter(function (o) { return !o.catalogue; });

  var h = '<div class="card">' +
    '<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">' +
      '<div><strong>Bucket:</strong> <code>' + escapeHtml(d.bucket) + '</code>' +
      '<span class="muted"> &middot; ' + videos.length + ' video file(s) &middot; ' + catalogue.length +
      ' in the catalogue &middot; ' + free.length + ' waiting</span></div>' +
      '<button class="btn btn-secondary btn-sm" onclick="loadTrainingAdminTab()">Refresh</button>' +
    '</div>' +
    (d.notice ? '<p style="margin:10px 0 0;color:var(--text-secondary,#94a3b8)">' + escapeHtml(d.notice) + '</p>' : '') +
    (!d.configured ? '<p style="margin:10px 0 0;color:#e5484d">The screen cannot list the bucket: the deployment has no storage credential. Set R2_TRAINING_ACCESS_KEY and R2_TRAINING_SECRET, then restart.</p>' : '') +
    '</div>';

  if (missing.length) {
    h += card('Lessons whose file is not in the bucket',
      '<p>The customer list would show these and the play would fail. Upload the file, or untick Published to retire the row.</p>' +
      '<table class="table"><thead><tr><th>Title</th><th>Object key</th><th>Published</th></tr></thead><tbody>' +
      missing.map(function (m) {
        return '<tr><td>' + escapeHtml(m.title) + '</td><td><code>' + escapeHtml(m.object_key) + '</code></td><td>' +
          (m.is_published ? 'yes' : 'no') + '</td></tr>';
      }).join('') + '</tbody></table>');
  }

  h += '<div class="card"><h3>In the bucket</h3>';
  if (!objects.length) {
    h += '<p>' + escapeHtml(d.notice || 'The bucket is empty.') + '</p>';
  } else {
    h += '<table class="table"><thead><tr><th>Object</th><th>Size</th><th>Status</th><th style="min-width:280px">Add to the catalogue</th></tr></thead><tbody>';
    objects.forEach(function (o, i) {
      if (!o.is_video) {
        h += '<tr><td><code>' + escapeHtml(o.key) + '</code></td><td>' + taSize(o.size_bytes) + '</td>' +
          '<td class="muted">not a video file</td><td class="muted">—</td></tr>';
        return;
      }
      if (o.catalogue) {
        h += '<tr><td><code>' + escapeHtml(o.key) + '</code></td><td>' + taSize(o.size_bytes) + '</td>' +
          '<td>✅ ' + escapeHtml(o.catalogue.title) + (o.catalogue.is_published ? '' : ' (hidden)') + '</td>' +
          '<td class="muted">already in the catalogue</td></tr>';
        return;
      }
      var defaultTitle = o.key.split('/').pop().replace(/\.[^.]+$/, '').replace(/[-_]+/g, ' ');
      h += '<tr><td><code>' + escapeHtml(o.key) + '</code></td><td>' + taSize(o.size_bytes) + '</td>' +
        '<td class="muted">waiting</td><td>' +
        '<input id="taTitle' + i + '" type="text" placeholder="Lesson title" value="' + escapeHtmlAttr(defaultTitle) + '" style="width:100%;margin-bottom:6px">' +
        '<div style="display:flex;gap:6px;align-items:center">' +
          '<input id="taMins' + i + '" type="number" min="0" step="0.5" placeholder="Minutes" style="width:90px">' +
          '<button class="btn btn-primary btn-sm" id="taAdd' + i + '" onclick="taAdd(' + i + ')">Add lesson</button>' +
        '</div></td></tr>';
    });
    h += '</tbody></table>';
  }
  h += '</div>';

  h += '<div class="card"><h3>The catalogue customers see</h3>';
  if (!catalogue.length) {
    h += '<p>No lessons yet. Add one from the list above; it appears on every paid workspace\'s Training tab immediately.</p>';
  } else {
    h += '<table class="table"><thead><tr><th>Title</th><th>Description</th><th style="width:90px">Minutes</th><th style="width:80px">Order</th><th style="width:90px">Published</th><th></th></tr></thead><tbody>';
    catalogue.forEach(function (v) {
      h += '<tr id="taRow-' + v.id + '">' +
        '<td><input id="taRowTitle-' + v.id + '" type="text" value="' + escapeHtmlAttr(v.title) + '" style="width:100%"></td>' +
        '<td><input id="taRowDesc-' + v.id + '" type="text" value="' + escapeHtmlAttr(v.description || '') + '" placeholder="optional" style="width:100%"></td>' +
        '<td><input id="taRowMins-' + v.id + '" type="number" min="0" step="0.5" value="' + taMinutes(v.duration_seconds) + '" style="width:80px"></td>' +
        '<td><input id="taRowSort-' + v.id + '" type="number" step="5" value="' + (Number(v.sort_order) || 0) + '" style="width:70px"></td>' +
        '<td><input id="taRowPub-' + v.id + '" type="checkbox"' + (v.is_published ? ' checked' : '') + '></td>' +
        '<td><button class="btn btn-primary btn-sm" id="taSave-' + v.id + '" onclick="taSave(\'' + v.id + '\')">Save</button></td>' +
        '</tr>' +
        '<tr><td colspan="6" class="muted" style="font-size:12px;padding-top:0">Key: <code>' + escapeHtml(v.object_key) + '</code></td></tr>';
    });
    h += '</tbody></table>';
  }
  h += '</div>';
  el.innerHTML = h;
}

async function taAdd(index) {
  var d = TA_STATE.data;
  if (!d) return;
  var obj = (d.objects || [])[index];
  if (!obj) return;
  var titleEl = document.getElementById('taTitle' + index);
  var minsEl = document.getElementById('taMins' + index);
  var btn = document.getElementById('taAdd' + index);
  var title = titleEl ? titleEl.value.trim() : '';
  var mins = parseFloat((minsEl && minsEl.value) || '0');
  if (!isFinite(mins) || mins < 0) mins = 0;
  if (btn) { btn.disabled = true; btn.textContent = 'Adding…'; }
  try {
    await API.post('/v1/admin/training/videos', {
      object_key: obj.key,
      title: title || undefined,
      duration_seconds: Math.round(mins * 60)
    });
    toast('Added. Every paid workspace sees it on its Training tab.', 'success');
    await loadTrainingAdminTab();
  } catch (e) {
    toast(e.message, 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Add lesson'; }
  }
}

async function taSave(id) {
  var title = (document.getElementById('taRowTitle-' + id) || {}).value || '';
  var desc = (document.getElementById('taRowDesc-' + id) || {}).value || '';
  var mins = parseFloat((document.getElementById('taRowMins-' + id) || {}).value || '0');
  var sort = parseInt((document.getElementById('taRowSort-' + id) || {}).value || '0', 10);
  var pub = !!(document.getElementById('taRowPub-' + id) || {}).checked;
  if (!isFinite(mins) || mins < 0) mins = 0;
  if (!isFinite(sort)) sort = 0;
  var btn = document.getElementById('taSave-' + id);
  if (btn) { btn.disabled = true; btn.textContent = 'Saving…'; }
  try {
    await API.patch('/v1/admin/training/videos/' + encodeURIComponent(id), {
      title: title.trim() || undefined,
      description: desc.trim(),
      duration_seconds: Math.round(mins * 60),
      sort_order: sort,
      is_published: pub
    });
    toast('Saved.', 'success');
    await loadTrainingAdminTab();
  } catch (e) {
    toast(e.message, 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Save'; }
  }
}

TAB_RENDERERS['training-admin'] = trainingAdminShell;
TAB_LOADERS['training-admin'] = loadTrainingAdminTab;
