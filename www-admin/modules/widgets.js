/* CoreSwift ADMIN console module: widgets
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── Widgets: this tab was a placeholder while the backend served the whole support-widget
// surface (src/support_widgets, mounted at /api/widgets): GET+POST /widgets, PATCH+DELETE
// /widgets/:id and the same four on /widgets/inboxes. The tenant shell (www-app/coreswift) already
// drove them; the operator console showed a static paragraph. Same residual dead-endpoint class as
// the Bookings tab above.
// PATCH /api/widgets/:id and /api/widgets/inboxes/:id had no caller in this console (nor in the
// tenant twin): the operator could create and delete but never rename a widget, recolour it, switch
// it off or change where an inbox forwards. Both now edit from the row.
var WGW = { widgets: [], inboxes: [] };
function wgAttr(v) { return escapeHtmlAttr(v == null ? '' : String(v)); }

function wgEditInbox(id) {
  const i = (WGW.inboxes || []).find(function (x) { return String(x.id) === String(id); });
  if (!i) { toast('That inbox is not on this screen any more — reload the tab', 'error'); return; }
  showModal('Edit the inbox "' + escapeHtml(i.name || '') + '"',
    '<div class="form-group"><label>Name</label><input type="text" id="wgEditInboxName" value="' + wgAttr(i.name) + '"></div>' +
    '<div class="form-group"><label>Forward address</label><input type="email" id="wgEditInboxFwd" value="' + wgAttr(i.email_fwd) + '" placeholder="support@yourdomain.com"></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">Tickets that land in this inbox are forwarded to this address.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="wgEditInboxSave">Save changes</button>');
  const b = document.getElementById('wgEditInboxSave');
  if (b) b.addEventListener('click', async function () {
    const name = (document.getElementById('wgEditInboxName').value || '').trim();
    if (!name) { toast('Inbox name is required', 'error'); return; }
    b.disabled = true;
    try {
      await API.patch('/widgets/inboxes/' + encodeURIComponent(id), {
        name: name, email_fwd: (document.getElementById('wgEditInboxFwd').value || '').trim() || null
      });
      closeModal(); toast('Inbox updated', 'success'); await loadWidgetsTab();
    } catch (e) { toast('Save failed: ' + e.message, 'error'); b.disabled = false; }
  });
}

function wgEditWidget(id) {
  const w = (WGW.widgets || []).find(function (x) { return String(x.id) === String(id); });
  if (!w) { toast('That widget is not on this screen any more — reload the tab', 'error'); return; }
  const wpos = ['bottom-right', 'bottom-left'];
  showModal('Edit the widget "' + escapeHtml(w.name || '') + '"',
    '<div class="form-group"><label>Name</label><input type="text" id="wgEditName" value="' + wgAttr(w.name) + '"></div>' +
    '<div class="form-group"><label>Theme colour</label><input type="text" id="wgEditColor" value="' + wgAttr(w.theme_color) + '"></div>' +
    '<div class="form-group"><label>Greeting</label><input type="text" id="wgEditGreeting" value="' + wgAttr(w.greeting) + '" placeholder="Hi! How can we help?"></div>' +
    '<div class="form-group"><label>Position</label><select id="wgEditPos">' +
      wpos.map(function (p) { return '<option value="' + p + '"' + (p === w.position ? ' selected' : '') + '>' + p + '</option>'; }).join('') +
      '</select></div>' +
    '<div class="form-group"><label><input type="checkbox" id="wgEditOn" style="width:auto"' + (w.is_active ? ' checked' : '') + '> Shown on the sites where the embed snippet is pasted</label></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="wgEditSave">Save changes</button>');
  const b = document.getElementById('wgEditSave');
  if (b) b.addEventListener('click', async function () {
    const name = (document.getElementById('wgEditName').value || '').trim();
    if (!name) { toast('Widget name is required', 'error'); return; }
    b.disabled = true;
    try {
      await API.patch('/widgets/' + encodeURIComponent(id), {
        name: name,
        theme_color: (document.getElementById('wgEditColor').value || '').trim() || null,
        greeting: (document.getElementById('wgEditGreeting').value || '').trim() || null,
        position: document.getElementById('wgEditPos').value,
        is_active: document.getElementById('wgEditOn').checked
      });
      closeModal(); toast('Widget updated', 'success'); await loadWidgetsTab();
    } catch (e) { toast('Save failed: ' + e.message, 'error'); b.disabled = false; }
  });
}

function widgetsShell() {
  return pageHeader('Widgets', 'Support widgets and the inboxes their tickets land in',
    '<button class="btn btn-secondary btn-sm" onclick="wgNewInbox()">+ New Inbox</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="wgNewWidget()">+ New Widget</button>') +
    '<div id="wgContent"><div class="loading-wrap"><div class="spinner"></div> Loading widgets...</div></div>';
}

async function loadWidgetsTab() {
  const el = document.getElementById('wgContent');
  if (!el) return;
  let widgets = [];
  let inboxes = [];
  try {
    widgets = famList(await API.get('/widgets'), 'widgets');
    inboxes = famList(await API.get('/widgets/inboxes'), 'inboxes');
  } catch (e) { el.innerHTML = icErr('Could not read the support widgets', e.message); return; }
  WGW.widgets = widgets; WGW.inboxes = inboxes;
  const inboxById = {};
  inboxes.forEach(function (i) { inboxById[i.id] = i; });
  let h = card('Inboxes (' + inboxes.length + ')',
    '<p style="color:var(--text-secondary);margin:0">A widget sends its tickets to one of these.</p>' +
    dataTable(['Name', 'Forward address', 'Created', ''],
      inboxes.map(function (i) {
        return [
          escapeHtml(i.name || '—'),
          escapeHtml(i.email_fwd || '—'),
          escapeHtml(i.created_at ? new Date(i.created_at).toLocaleDateString() : '—'),
          '<button class="btn btn-ghost btn-xs" onclick="wgEditInbox(\'' + escapeHtmlAttr(i.id) + '\')">Edit</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="wgDeleteInbox(\'' + escapeHtmlAttr(i.id) + '\')">Delete</button>'
        ];
      }), 'No inboxes yet — create one before adding a widget.'), '');
  h += '<br>' + card('Widgets (' + widgets.length + ')',
    '<p style="color:var(--text-secondary);margin:0">Paste a widget\'s embed snippet onto the site ' +
    'you want it on — the snippet is shown when the widget is created and any time afterwards with ' +
    '<strong>Get code</strong> on its row.</p>' +
    dataTable(['Name', 'Slug', 'Inbox', 'Position', 'Active', ''],
      widgets.map(function (w) {
        const inb = inboxById[w.inbox_id];
        return [
          escapeHtml(w.name || '—'),
          '<code>' + escapeHtml(w.slug || '') + '</code>',
          escapeHtml(inb ? inb.name : '—'),
          escapeHtml(w.position || '—'),
          w.is_active
            ? '<span class="badge badge-success">yes</span>'
            : '<span class="badge badge-muted">no</span>',
          '<button class="btn btn-ghost btn-xs" onclick="wgShowEmbedFor(\'' + escapeHtmlAttr(w.id) + '\')">Get code</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="wgEditWidget(\'' + escapeHtmlAttr(w.id) + '\')">Edit</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="wgDeleteWidget(\'' + escapeHtmlAttr(w.id) + '\')">Delete</button>'
        ];
      }), 'No widgets yet.'), '');
  el.innerHTML = h;
}

function wgNewInbox() {
  showModal('New ticket inbox',
    '<div class="form-group"><label>Name</label><input type="text" id="wgInboxName" placeholder="Support"></div>' +
    '<div class="form-group"><label>Forward address</label><input type="email" id="wgInboxFwd" placeholder="support@yourdomain.com"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="wgInboxSave">Create</button>');
  const b = document.getElementById('wgInboxSave');
  if (b) b.addEventListener('click', async function () {
    const name = (document.getElementById('wgInboxName').value || '').trim();
    if (!name) { toast('Inbox name is required', 'error'); return; }
    b.disabled = true;
    try {
      await API.post('/widgets/inboxes', {
        name: name,
        email_fwd: (document.getElementById('wgInboxFwd').value || '').trim() || null
      });
      closeModal(); toast('Inbox created', 'success'); await loadWidgetsTab();
    } catch (e) { toast('Create failed: ' + e.message, 'error'); b.disabled = false; }
  });
}

function wgNewWidget() {
  showModal('New support widget',
    '<div class="form-group"><label>Name</label><input type="text" id="wgName" placeholder="Website chat"></div>' +
    '<div class="form-group"><label>Theme colour</label><input type="text" id="wgColor" value="#6366f1"></div>' +
    '<div class="form-group"><label>Greeting</label><input type="text" id="wgGreeting" placeholder="Hi! How can we help?"></div>' +
    '<div class="form-group"><label>Position</label><select id="wgPos">' +
      '<option value="bottom-right">bottom-right</option><option value="bottom-left">bottom-left</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="wgSave">Create</button>');
  const b = document.getElementById('wgSave');
  if (b) b.addEventListener('click', async function () {
    const name = (document.getElementById('wgName').value || '').trim();
    if (!name) { toast('Widget name is required', 'error'); return; }
    b.disabled = true;
    let res = null;
    try {
      res = await API.post('/widgets', {
        name: name,
        theme_color: (document.getElementById('wgColor').value || '').trim() || null,
        greeting: (document.getElementById('wgGreeting').value || '').trim() || null,
        position: document.getElementById('wgPos').value
      });
    } catch (e) { toast('Create failed: ' + e.message, 'error'); b.disabled = false; return; }
    closeModal();
    toast('Widget created', 'success');
    await loadWidgetsTab();
    // The embed snippet is only returned by the CREATE response (GET /widgets serves the widget
    // row, which has no embed_code column), so it is shown here — it is the whole point of making
    // a widget: paste it on the site you want it on.
    if (res && res.embed_code) {
      showModal('Embed code — ' + (name || 'widget'),
        '<p style="color:var(--text-secondary);margin:0 0 8px">Paste this where the widget should ' +
        'appear on your site.</p>' +
        '<textarea readonly rows="3" style="width:100%;font-family:monospace;font-size:.8rem">' +
        escapeHtml(res.embed_code) + '</textarea>',
        '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
    }
  });
}

function wgDeleteInbox(id) {
  if (!confirm('Delete this inbox?')) return;
  API.del('/widgets/inboxes/' + encodeURIComponent(id))
    .then(function () { toast('Inbox deleted', 'success'); loadWidgetsTab(); })
    .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}

/** "Get code" on an existing widget row — the snippet used to exist only on the create response,
 *  so a widget whose modal was closed (or made months ago) could never be installed. GET
 *  /widgets/<id>/embed answers the same three strings, tenant-scoped (2026-12-10). */
async function wgShowEmbedFor(id) {
  const w = (WGW.widgets || []).find(function (x) { return String(x.id) === String(id); });
  let res = null;
  try {
    res = await API.get('/widgets/' + encodeURIComponent(id) + '/embed');
  } catch (e) { toast('Could not load the embed code: ' + e.message, 'error'); return; }
  if (!res || !res.embed_code) { toast('The server did not return an embed code', 'error'); return; }
  showModal('Embed code — ' + escapeHtml((w && w.name) || 'widget'),
    '<p style="color:var(--text-secondary);margin:0 0 8px">Paste this where the widget should appear ' +
    'on your site (just before <code>&lt;/body&gt;</code>).</p>' +
    '<textarea readonly id="wgEmbedCode" rows="3" style="width:100%;font-family:monospace;font-size:.8rem">' +
    escapeHtml(res.embed_code) + '</textarea>',
    '<button class="btn btn-ghost" onclick="wgCopyCode()">Copy</button>' +
    '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
}

function wgCopyCode() {
  const el = document.getElementById('wgEmbedCode');
  if (!el) return;
  const done = function () { toast('Embed code copied', 'success'); };
  const fallback = function () {
    try { el.focus(); el.select(); document.execCommand('copy'); done(); }
    catch (e) { toast('Select the code and copy it', 'error'); }
  };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(el.value).then(done).catch(fallback);
  } else { fallback(); }
}

function wgDeleteWidget(id) {
  if (!confirm('Delete this widget?')) return;
  API.del('/widgets/' + encodeURIComponent(id))
    .then(function () { toast('Widget deleted', 'success'); loadWidgetsTab(); })
    .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}
TAB_RENDERERS['widgets'] = () => { return widgetsShell(); };

TAB_LOADERS['widgets'] = async () => { await loadWidgetsTab(); };
