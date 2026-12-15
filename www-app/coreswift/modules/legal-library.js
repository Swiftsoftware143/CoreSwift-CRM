/* CoreSwift console module: legal-library
 *
 * The account's LEGAL LIBRARY (David fleet standard, 2026-12-15):
 *   - store the legal text ONCE (campaign rules, privacy policy, reward terms, contact terms and
 *     the acknowledgement line);
 *   - every campaign / lead-capture form INHERITS the account default — no copy-paste;
 *   - a per-item override is possible and the item keeps the account default until it overrides
 *     one document (return to default clears it).
 * Every action calls the same /api/legal-library route the workspace API key and MCP tools reach.
 */
const LEGAL_LIB = { documents: [], is_portfolio: false, items: [] };

TAB_RENDERERS['legal-library'] = function legalLibraryRenderer() {
  return pageHeader('Legal Library',
      'Write your legal text once. Every campaign and lead-capture form inherits it; override only the item that needs different wording.',
      '<button class="btn btn-secondary btn-sm" onclick="legalLibLoad()">\u21bb Reload</button>') +
    '<div id="legalLibPortfolioNote" style="margin-bottom:12px;font-size:13px;color:var(--text-secondary)"></div>' +
    '<div id="legalLibDefaults">Loading\u2026</div>' +
    '<div style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:16px;margin-top:16px">' +
      '<h3 style="margin:0 0 4px;font-size:16px">Surfaces</h3>' +
      '<p style="margin:0 0 10px;color:var(--text-secondary);font-size:13px">Every place your legal text appears (email footer, SMS legal line, landing page footer, consent banner, checkout line, campaign terms) reads the account document above at runtime. Set an override only when one surface needs different wording.</p>' +
      '<div id="legalLibSurfaces">Loading\u2026</div>' +
    '</div>' +
    '<div style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:16px;margin-top:16px">' +
      '<h3 style="margin:0 0 4px;font-size:16px">Override for one item</h3>' +
      '<p style="margin:0 0 10px;color:var(--text-secondary);font-size:13px">' +
        'Pick a lead-capture form or a campaign. Each document shows whether it is inherited from the account default or overridden for this item. ' +
        'Overriding one item never changes the default or any other item.' +
      '</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<select id="legalLibItemKind" onchange="legalLibLoadItems()" aria-label="Item kind">' +
          '<option value="prequal_form">Lead-capture form</option>' +
          '<option value="campaign">Campaign</option>' +
        '</select>' +
        '<select id="legalLibItemId" onchange="legalLibLoadItem()" aria-label="Item" style="min-width:280px"><option value="">Loading\u2026</option></select>' +
      '</div>' +
      '<div id="legalLibItem" style="margin-top:12px"></div>' +
    '</div>';
};

TAB_LOADERS['legal-library'] = function () { legalLibLoad(); };

async function legalLibLoad() {
  const host = document.getElementById('legalLibDefaults');
  if (!host) return;
  try {
    const data = await API.get('/legal-library/documents');
    LEGAL_LIB.documents = data.documents || [];
    LEGAL_LIB.is_portfolio = !!data.is_portfolio;
    const note = document.getElementById('legalLibPortfolioNote');
    if (note) {
      note.textContent = LEGAL_LIB.is_portfolio
        ? 'This is an admin / portfolio account: its public forms show a plain link to one shared legal page per document kind (/legal/<kind>).'
        : 'This account\u2019s public forms open the legal text as a pop-up at the point of use \u2014 no extra page per form or campaign.';
    }
    let h = '';
    LEGAL_LIB.documents.forEach(function (d, i) {
      const id = 'll_' + d.doc_key;
      h += '<div style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:16px;margin-bottom:12px">' +
        '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">' +
          '<h3 style="margin:0;font-size:16px">' + escapeHtml(d.label) + '</h3>' +
          '<span style="font-size:12px;color:var(--text-secondary)">' +
            (d.set ? ('version ' + d.version) : 'not set yet') +
          '</span>' +
        '</div>' +
        '<p style="margin:4px 0 10px;color:var(--text-secondary);font-size:12px">Documents are inherited by every campaign and form that has no override. Editing here updates all of them at once.</p>' +
        '<label style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Title</label>' +
        '<input id="' + id + '_title" type="text" value="' + escapeHtmlAttr(d.title || '') + '" style="width:100%;margin-bottom:8px">' +
        '<label style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Legal text</label>' +
        '<textarea id="' + id + '_body" style="width:100%;min-height:110px;margin-bottom:8px" placeholder="Write the ' + escapeHtmlAttr(d.label) + ' here\u2026">' + escapeHtml(d.body || '') + '</textarea>' +
        '<label style="display:block;font-size:12px;font-weight:600;margin-bottom:4px">Acknowledgement line (shown beside the submit / claim action; optional)</label>' +
        '<input id="' + id + '_ack" type="text" value="' + escapeHtmlAttr(d.ack_line || '') + '" placeholder="For example: I agree to the terms and the privacy policy." style="width:100%;margin-bottom:8px">' +
        '<label style="font-size:12px;margin-right:14px"><input type="checkbox" id="' + id + '_pub" ' + (d.is_published ? 'checked' : '') + ' style="width:auto"> Published</label>' +
        '<button class="btn btn-primary btn-sm" onclick="legalLibSave(\'' + d.doc_key + '\')">Save ' + escapeHtml(d.label) + '</button>' +
        '<span id="' + id + '_msg" style="margin-left:10px;font-size:12px"></span>' +
      '</div>';
    });
    host.innerHTML = h;
    legalLibRenderSurfaces(data.surfaces || []);
    const kindSel = document.getElementById('legalLibItemKind');
    if (kindSel) legalLibLoadItems();
  } catch (e) {
    host.innerHTML = '<div class="card" style="padding:24px;color:var(--error)">Could not load the legal library: ' + escapeHtml(e.message) + '</div>';
  }
}

function legalLibRenderSurfaces(surfaces) {
  const host = document.getElementById('legalLibSurfaces');
  if (!host) return;
  if (!surfaces.length) { host.innerHTML = '<em style="font-size:13px;color:var(--text-secondary)">No surfaces.</em>'; return; }
  let h = '';
  surfaces.forEach(function (s) {
    const p = 'lls_' + s.surface;
    h += '<div style="border:1px solid var(--border);border-radius:10px;padding:12px;margin-bottom:10px">' +
      '<div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap">' +
        '<strong style="font-size:14px">' + escapeHtml(s.label) + '</strong>' +
        '<span style="font-size:11px;color:var(--text-secondary)">' + (s.source === 'surface_override' ? 'surface override' : 'uses ' + escapeHtml((s.doc_key || '').replace(/_/g, ' '))) + '</span>' +
      '</div>' +
      '<div style="white-space:pre-wrap;font-size:13px;margin:8px 0;color:var(--text-secondary)">' + escapeHtml(s.body || '') + '</div>' +
      '<div id="' + p + '_edit" style="display:none;margin-top:6px">' +
        '<textarea id="' + p + '_body" style="width:100%;min-height:80px;margin-bottom:6px" placeholder="Text for this surface only\u2026"></textarea>' +
        '<input id="' + p + '_ack" style="width:100%;margin-bottom:6px" placeholder="Acknowledgement line (optional)">' +
        '<button class="btn btn-primary btn-sm" onclick="legalLibSaveSurface(\'' + s.surface + '\')">Save surface override</button> ' +
        '<button class="btn btn-secondary btn-sm" onclick="legalLibCancelSurface(\'' + s.surface + '\')">Cancel</button>' +
      '</div>' +
      '<div style="margin-top:6px">' +
        '<button class="btn btn-secondary btn-sm" onclick="legalLibEditSurface(\'' + s.surface + '\')">Override this surface</button>' +
        (s.source === 'surface_override' ? ' <button class="btn btn-ghost btn-sm" onclick="legalLibClearSurface(\'' + s.surface + '\')">Use account default</button>' : '') +
      '</div>' +
      '<div id="' + p + '_msg" style="margin-top:6px;font-size:12px"></div>' +
    '</div>';
  });
  host.innerHTML = h;
}
function legalLibEditSurface(surface) {
  const ed = document.getElementById('lls_' + surface + '_edit');
  if (ed) ed.style.display = 'block';
}
function legalLibCancelSurface(surface) {
  const ed = document.getElementById('lls_' + surface + '_edit');
  if (ed) ed.style.display = 'none';
}
async function legalLibSaveSurface(surface) {
  const p = 'lls_' + surface;
  const bodyEl = document.getElementById(p + '_body');
  const ackEl = document.getElementById(p + '_ack');
  const msg = document.getElementById(p + '_msg');
  const body = bodyEl ? bodyEl.value : '';
  if (!body.trim()) {
    if (msg) { msg.style.color = 'var(--error)'; msg.textContent = 'Write the surface text first.'; }
    return;
  }
  try {
    const payload = { body: body };
    if (ackEl && ackEl.value.trim()) payload.ack_line = ackEl.value;
    await API.put('/legal-library/surfaces/' + encodeURIComponent(surface), payload);
    toast('Surface override saved.', 'success');
    legalLibLoad();
  } catch (e) {
    if (msg) { msg.style.color = 'var(--error)'; msg.textContent = e.message; }
    toast(e.message, 'error');
  }
}
async function legalLibClearSurface(surface) {
  try {
    await API.del('/legal-library/surfaces/' + encodeURIComponent(surface));
    toast('This surface follows the account default again.', 'success');
    legalLibLoad();
  } catch (e) {
    toast(e.message, 'error');
  }
}

async function legalLibSave(docKey) {
  const p = 'll_' + docKey;
  const bodyEl = document.getElementById(p + '_body');
  const titleEl = document.getElementById(p + '_title');
  const ackEl = document.getElementById(p + '_ack');
  const pubEl = document.getElementById(p + '_pub');
  const msgEl = document.getElementById(p + '_msg');
  const body = bodyEl ? bodyEl.value : '';
  if (!body.trim()) {
    if (msgEl) { msgEl.style.color = 'var(--error)'; msgEl.textContent = 'Write the legal text first.'; }
    return;
  }
  try {
    await API.put('/legal-library/documents/' + encodeURIComponent(docKey), {
      title: titleEl ? titleEl.value : '',
      body: body,
      ack_line: ackEl ? ackEl.value : '',
      is_published: pubEl ? !!pubEl.checked : true
    });
    if (msgEl) { msgEl.style.color = 'var(--success, #059669)'; msgEl.textContent = 'Saved \u2014 every item following the default now shows this text.'; }
    toast('Saved ' + docKey.replace(/_/g, ' ') + '.', 'success');
  } catch (e) {
    if (msgEl) { msgEl.style.color = 'var(--error)'; msgEl.textContent = e.message; }
    toast(e.message, 'error');
  }
}

async function legalLibLoadItems() {
  const kindSel = document.getElementById('legalLibItemKind');
  const idSel = document.getElementById('legalLibItemId');
  const host = document.getElementById('legalLibItem');
  if (!kindSel || !idSel) return;
  const kind = kindSel.value;
  if (host) host.innerHTML = '';
  idSel.innerHTML = '<option value="">Loading\u2026</option>';
  try {
    let items = [];
    if (kind === 'prequal_form') {
      const r = await API.get('/growth/prequal');
      items = (r.forms || []).map(function (f) { return { id: f.id, name: f.title + ' (/api/public/growth/prequal/' + f.slug + ')' }; });
    } else {
      const r = await API.get('/campaigns?per_page=100');
      items = (r.campaigns || []).map(function (c) { return { id: c.id, name: c.name }; });
    }
    LEGAL_LIB.items = items;
    if (!items.length) {
      idSel.innerHTML = '<option value="">No ' + (kind === 'prequal_form' ? 'lead-capture forms' : 'campaigns') + ' yet</option>';
      return;
    }
    idSel.innerHTML = items.map(function (it) {
      return '<option value="' + escapeHtmlAttr(it.id) + '">' + escapeHtml(it.name) + '</option>';
    }).join('');
    legalLibLoadItem();
  } catch (e) {
    idSel.innerHTML = '<option value="">Could not load items: ' + escapeHtml(e.message) + '</option>';
  }
}

function legalLibSourceBadge(d) {
  if (d.source === 'override') return '<span style="font-size:11px;font-weight:700;padding:2px 8px;border-radius:9px;background:#fef3c7;color:#92400e">Overridden for this item</span>';
  if (d.source === 'account_default') return '<span style="font-size:11px;font-weight:700;padding:2px 8px;border-radius:9px;background:#dcfce7;color:#166534">Inherited from account default</span>';
  return '<span style="font-size:11px;font-weight:700;padding:2px 8px;border-radius:9px;background:var(--bg-secondary);color:var(--text-muted)">Not set</span>';
}

async function legalLibLoadItem() {
  const kindEl = document.getElementById('legalLibItemKind');
  const idEl = document.getElementById('legalLibItemId');
  const host = document.getElementById('legalLibItem');
  if (!kindEl || !idEl || !host) return;
  const kind = kindEl.value, id = idEl.value;
  if (!id) { host.innerHTML = ''; return; }
  host.innerHTML = 'Loading\u2026';
  try {
    const data = await API.get('/legal-library/items/' + encodeURIComponent(kind) + '/' + encodeURIComponent(id));
    let h = '';
    (data.documents || []).forEach(function (d) {
      const p = 'lli_' + d.doc_key;
      h += '<div style="border:1px solid var(--border);border-radius:10px;padding:12px;margin-bottom:10px">' +
        '<div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap">' +
          '<strong style="font-size:14px">' + escapeHtml(d.label) + '</strong>' + legalLibSourceBadge(d) +
        '</div>' +
        '<div id="' + p + '_view" style="white-space:pre-wrap;font-size:13px;margin:8px 0;color:var(--text-secondary)">' +
          (d.body ? escapeHtml(d.body) : '<em>No legal text yet \u2014 write it in the account library above.</em>') +
        '</div>' +
        '<div id="' + p + '_edit" style="display:none;margin-top:8px">' +
          '<textarea id="' + p + '_body" style="width:100%;min-height:90px;margin-bottom:6px" placeholder="Text used ONLY for this item\u2026"></textarea>' +
          '<input id="' + p + '_ack" style="width:100%;margin-bottom:6px" placeholder="Acknowledgement line for this item (optional)">' +
          '<button class="btn btn-primary btn-sm" onclick="legalLibSaveOverride(\'' + d.doc_key + '\')">Save override</button> ' +
          '<button class="btn btn-secondary btn-sm" onclick="legalLibCancelOverride(\'' + d.doc_key + '\')">Cancel</button>' +
        '</div>' +
        '<div style="margin-top:6px">' +
          '<button class="btn btn-secondary btn-sm" onclick="legalLibEditOverride(\'' + d.doc_key + '\')">Override for this item</button>' +
          (d.source === 'override' ? ' <button class="btn btn-ghost btn-sm" onclick="legalLibClearOverride(\'' + d.doc_key + '\')">Use account default</button>' : '') +
        '</div>' +
        '<div id="' + p + '_msg" style="margin-top:6px;font-size:12px"></div>' +
      '</div>';
    });
    host.innerHTML = h;
  } catch (e) {
    host.innerHTML = '<div style="color:var(--error);font-size:13px">Could not load the item\u2019s legal terms: ' + escapeHtml(e.message) + '</div>';
  }
}

function legalLibEditOverride(docKey) {
  const ed = document.getElementById('lli_' + docKey + '_edit');
  if (ed) ed.style.display = 'block';
}

function legalLibCancelOverride(docKey) {
  const ed = document.getElementById('lli_' + docKey + '_edit');
  if (ed) ed.style.display = 'none';
}

async function legalLibSaveOverride(docKey) {
  const kind = (document.getElementById('legalLibItemKind') || {}).value;
  const id = (document.getElementById('legalLibItemId') || {}).value;
  const bodyEl = document.getElementById('lli_' + docKey + '_body');
  const ackEl = document.getElementById('lli_' + docKey + '_ack');
  const msg = document.getElementById('lli_' + docKey + '_msg');
  const body = bodyEl ? bodyEl.value : '';
  if (!body.trim()) {
    if (msg) { msg.style.color = 'var(--error)'; msg.textContent = 'Write the text for this item first.'; }
    return;
  }
  try {
    const payload = { body: body };
    if (ackEl && ackEl.value.trim()) payload.ack_line = ackEl.value;
    await API.put('/legal-library/items/' + encodeURIComponent(kind) + '/' + encodeURIComponent(id) + '/override/' + encodeURIComponent(docKey), payload);
    toast('Override saved for this item only.', 'success');
    legalLibLoadItem();
  } catch (e) {
    if (msg) { msg.style.color = 'var(--error)'; msg.textContent = e.message; }
    toast(e.message, 'error');
  }
}

async function legalLibClearOverride(docKey) {
  const kind = (document.getElementById('legalLibItemKind') || {}).value;
  const id = (document.getElementById('legalLibItemId') || {}).value;
  try {
    await API.del('/legal-library/items/' + encodeURIComponent(kind) + '/' + encodeURIComponent(id) + '/override/' + encodeURIComponent(docKey));
    toast('This item follows the account default again.', 'success');
    legalLibLoadItem();
  } catch (e) {
    toast(e.message, 'error');
  }
}
