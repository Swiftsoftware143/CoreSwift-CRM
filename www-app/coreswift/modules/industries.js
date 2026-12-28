/* CoreSwift console module: industries
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// ===== END KEYBOARD SHORTCUTS =====

// ===== INDUSTRIES (GET/POST/DELETE /api/industries) =====
// The industry-dashboard module ("industry tabs"). Nothing in this panel is invented: the catalogue
// is GET /industries/available, the Active badges are GET /industries (which filters is_active), and
// the counter is GET /industries/limit's current/max — the same number GET /auth/me/usage reports,
// so the panel cannot claim a tab the server does not count. A 402 (the plan's limit_max_industries
// assignment is off) is reported verbatim instead of being rendered as "0 of 1".
async function loadIndustriesPanel() {
  const el = document.getElementById('industriesPanel');
  if (!el) return;
  try {
    const [limit, available, active] = await Promise.all([
      API.get('/industries/limit'),
      API.get('/industries/available'),
      API.get('/industries'),
    ]);
    const all = famList(available, 'industries');
    const activeSlugs = new Set(famList(active, 'industries').map(d => d.industry_slug));
    const max = (limit && typeof limit.max === 'number') ? limit.max : -1;
    const current = (limit && typeof limit.current === 'number') ? limit.current : activeSlugs.size;
    const cap = (max < 0)
      ? (current + ' active · no ceiling on this plan')
      : (current + ' of ' + max + ' active');
    let rows = all.map(i => {
      const on = activeSlugs.has(i.slug);
      const action = on
        ? '<button class="btn btn-secondary btn-sm" onclick="deactivateIndustry(\'' + i.slug + '\')">Deactivate</button>'
        : '<button class="btn btn-primary btn-sm" onclick="activateIndustry(\'' + i.slug + '\')">Activate</button>';
      return '<tr>' +
        '<td>' + escapeHtml((i.icon || '') + ' ' + (i.name || i.slug)) + '</td>' +
        '<td>' + escapeHtml(i.description || '—') + '</td>' +
        '<td>' + (on ? '<span class="badge badge-success">Active</span>' : '<span class="badge badge-muted">Inactive</span>') + '</td>' +
        '<td>' + action + '</td></tr>';
    });
    const head = card('Industry tabs',
      '<p style="color:var(--text-secondary);margin-bottom:12px">' + escapeHtml(cap) +
      ' — an active industry tab is what the account dashboard and its automations are shaped from.</p>');
    el.innerHTML = head + (all.length
      ? '<div class="card"><div class="table-wrap"><table><thead><tr><th>Industry</th><th>What it configures</th><th>Status</th><th></th></tr></thead><tbody>' + rows.join('') + '</tbody></table></div></div>'
      : '<div class="card"><div class="card-body"><div class="empty-state"><div class="empty-icon">🏭</div><h3>No industries</h3><p>The catalogue is empty.</p></div></div></div>');
  } catch (e) {
    el.innerHTML = card('Industry tabs',
      '<p style="color:var(--text-secondary)">Industry tabs unavailable: ' + escapeHtml(String(e.message || e)) + '</p>');
  }
}

async function activateIndustry(slug) {
  try {
    await API.post('/industries', { industry_slug: slug });
    toast('Industry tab activated', 'success');
  } catch (e) { toast(String(e.message || e), 'error'); }
  await loadIndustriesPanel();
  loadUsage();
}

async function deactivateIndustry(slug) {
  try {
    await API.del('/industries/' + encodeURIComponent(slug));
    toast('Industry tab deactivated', 'success');
  } catch (e) { toast(String(e.message || e), 'error'); }
  await loadIndustriesPanel();
  loadUsage();
}

// ===== INDUSTRY PACKS (kanban t_57952d51) =====
// "What kind of business is this?" — GET /industry-packs, /:code/preview and POST /:code/load.
// A pack loads ONE pipeline, tags, a service list WITHOUT prices, draft emails and DRAFT
// automations. The preview shows exactly what will be added; loading twice adds nothing, existing
// data is never changed, and nothing is sent (emails are draft campaigns, automations are off).
var IPACKS = { packs: [], loaded: [], selected: '', preview: null };

async function ipackFetch() {
  const d = await API.get('/industry-packs');
  IPACKS.packs = (d && d.packs) || [];
  IPACKS.loaded = (d && d.loaded) || [];
  if (!IPACKS.selected && IPACKS.packs.length) IPACKS.selected = IPACKS.packs[0].code;
  return IPACKS;
}
function ipackLoadedFor(code) {
  return (IPACKS.loaded || []).filter(function (l) { return l.pack_code === code; })[0] || null;
}
function ipackSummaryText(l) {
  const s = (l && l.summary) || {};
  const parts = [];
  if (s.pipeline && s.pipeline.name) parts.push('1 pipeline (' + s.pipeline.name + ')');
  if (typeof s.tags === 'number') parts.push(s.tags + ' tags');
  if (typeof s.services === 'number') parts.push(s.services + ' services (no prices)');
  if (typeof s.emails === 'number') parts.push(s.emails + ' draft emails');
  if (typeof s.automations === 'number') parts.push(s.automations + ' draft automations');
  return parts.join(' · ') || 'Loaded';
}
function ipackPreviewHtml(d) {
  if (!d) return '';
  if (d.already_loaded) {
    return '<div class="card" style="background:var(--bg-secondary,#f8fafc)"><div class="card-body"><p style="margin:0"><strong>' +
      escapeHtml(d.pack.name) + '</strong> is already loaded on this account at version ' +
      escapeHtml(String((d.loaded && d.loaded.pack_version) || '')) +
      '. Loading it again adds nothing.</p></div></div>';
  }
  const w = d.will_add || {};
  const stages = ((w.pipeline && w.pipeline.stages) || []).map(function (s) { return escapeHtml(s.name); }).join(' → ');
  const list = function (rows, fn) {
    return '<ul style="margin:4px 0 10px 18px;padding:0">' + (rows || []).map(fn).join('') + '</ul>';
  };
  return '<div class="card" style="background:var(--bg-secondary,#f8fafc)"><div class="card-body">' +
    '<h4 style="margin:0 0 6px">Preview — what loading ' + escapeHtml(d.pack.name) + ' (v' + escapeHtml(String(d.pack.version)) + ') will add</h4>' +
    '<p class="muted" style="margin:0 0 8px">Nothing is sent: emails arrive as DRAFT campaigns and automations as DRAFTS. Existing records are never changed; a name already taken gets the pack name added.</p>' +
    '<p style="margin:0 0 2px"><strong>Pipeline:</strong> ' + escapeHtml((w.pipeline && w.pipeline.name) || '') + '</p>' +
    '<p class="muted" style="margin:0 0 10px">' + stages + '</p>' +
    '<p style="margin:0"><strong>Tags:</strong></p>' + list(w.tags, function (t) {
      return '<li>' + escapeHtml(t.name) + (t.renamed ? ' <span class="muted">(pack name added — “' + escapeHtml(t.pack_name) + '” was taken)</span>' : '') + '</li>';
    }) +
    '<p style="margin:0"><strong>Services (no prices):</strong></p>' + list(w.services, function (s) {
      return '<li>' + escapeHtml(s.name) + ' <span class="muted">— No price set' + (s.renamed ? ' (pack name added)' : '') + '</span></li>';
    }) +
    '<p style="margin:0"><strong>Draft emails:</strong></p>' + list(w.emails, function (e) {
      return '<li>' + escapeHtml(e.name) + ' <span class="muted">— Draft · ' + e.steps + ' step' + (e.steps === 1 ? '' : 's') + (e.renamed ? ' (pack name added)' : '') + '</span></li>';
    }) +
    '<p style="margin:0"><strong>Draft automations:</strong></p>' + list(w.automations, function (a) {
      return '<li>' + escapeHtml(a.name) + ' <span class="muted">— Draft (off) · starts on ' + escapeHtml(a.trigger_type) + ' · ' + a.steps + ' step' + (a.steps === 1 ? '' : 's') + (a.renamed ? ' (pack name added)' : '') + '</span></li>';
    }) +
    '<p style="margin:8px 0 0"><span class="badge badge-muted">Nothing sent by loading</span></p>' +
    '</div></div>';
}
function ipackPanelHtml() {
  const packs = IPACKS.packs || [];
  const loaded = IPACKS.loaded || [];
  if (!packs.length) {
    return card('What kind of business is this?', '<p class="muted" style="margin:0">No business packs are available right now.</p>');
  }
  const opts = packs.map(function (p) {
    const l = ipackLoadedFor(p.code);
    return '<option value="' + escapeHtmlAttr(p.code) + '"' + (p.code === IPACKS.selected ? ' selected' : '') + '>' +
      escapeHtml(p.name) + (l ? ' (loaded, v' + l.pack_version + ')' : '') + '</option>';
  }).join('');
  const loadedRows = loaded.length
    ? '<div class="table-wrap"><table><thead><tr><th>Business type</th><th>Version loaded</th><th>What it added</th><th>When</th></tr></thead><tbody>' +
      loaded.map(function (l) {
        return '<tr><td>' + escapeHtml(l.pack_name) + (l.up_to_date ? '' : ' <span class="badge">newer pack available — this account keeps version ' + l.pack_version + '</span>') + '</td>' +
          '<td>v' + l.pack_version + '</td><td>' + escapeHtml(ipackSummaryText(l)) + '</td><td>' + escapeHtml(new Date(l.created_at).toLocaleString()) + '</td></tr>';
      }).join('') + '</tbody></table></div>'
    : '<p class="muted" style="margin:8px 0 0">No business type loaded yet. Pick one above and preview what it adds — nothing is sent until you turn an automation on.</p>';
  return card('What kind of business is this?',
    '<p style="color:var(--text-secondary);margin:0 0 10px">One-line guide: pick your trade and CoreSwift adds one pipeline, tags, a service list (no prices), draft emails and draft automations — nothing is sent until you turn it on, existing records are never changed, and loading twice adds nothing.</p>' +
    '<div class="form-group" style="max-width:520px;margin-bottom:10px"><label for="ipackSelect">Business type</label>' +
    '<select id="ipackSelect" onchange="ipackSelect(this.value)">' + opts + '</select></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px">' +
      '<button class="btn btn-secondary btn-sm" id="ipackPreviewBtn" onclick="ipackPreview()">Preview what will be added</button>' +
      '<button class="btn btn-primary btn-sm" id="ipackLoadBtn" onclick="ipackLoad()">Load this pack</button>' +
    '</div>' +
    '<div id="ipackPreviewOut">' + (IPACKS.preview ? ipackPreviewHtml(IPACKS.preview) : '') + '</div>' +
    '<div id="ipackLoadedOut" style="margin-top:12px">' + loadedRows + '</div>');
}
function ipackSelect(code) {
  IPACKS.selected = code;
  IPACKS.preview = null;
  const out = document.getElementById('ipackPreviewOut');
  if (out) out.innerHTML = '';
}
async function ipackPreview() {
  const sel = document.getElementById('ipackSelect');
  const code = (sel && sel.value) || IPACKS.selected;
  if (!code) return;
  IPACKS.selected = code;
  const out = document.getElementById('ipackPreviewOut');
  if (out) out.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Checking what will be added…</div>';
  try {
    IPACKS.preview = await API.get('/industry-packs/' + encodeURIComponent(code) + '/preview');
    if (out) out.innerHTML = ipackPreviewHtml(IPACKS.preview);
  } catch (e) {
    if (out) out.innerHTML = '<p style="color:var(--danger);margin:0">Could not preview this pack: ' + escapeHtml(e.message || String(e)) + '</p>';
  }
}
async function ipackLoad() {
  const sel = document.getElementById('ipackSelect');
  const code = (sel && sel.value) || IPACKS.selected;
  if (!code) return;
  const pack = (IPACKS.packs || []).filter(function (p) { return p.code === code; })[0] || { name: code };
  const ask = 'Load the ' + pack.name + ' pack into this account? It adds one pipeline, tags, services with no prices, draft emails and draft automations. Nothing is sent until you turn an automation on.';
  if (typeof confirmThen === 'function' ? !confirmThen(ask) : !confirm(ask)) return;
  try {
    const r = await API.post('/industry-packs/' + encodeURIComponent(code) + '/load', {});
    if (r && r.already_loaded) toast((r.note || 'This pack is already loaded — nothing was added.'), 'info');
    else toast((r && r.note) || 'Pack loaded — automations and emails are drafts.', 'success');
    IPACKS.preview = null;
    await ipackRefreshAll();
  } catch (e) { toast(String(e.message || e), 'error'); }
}
async function ipackRefreshAll() {
  const targets = [document.getElementById('industryPackPanel'), document.getElementById('industryPackSettings')]
    .filter(function (el) { return !!el; });
  if (!targets.length) return;
  try {
    await ipackFetch();
    targets.forEach(function (el) { el.innerHTML = ipackPanelHtml(); });
  } catch (e) {
    const msg = '<div class="card"><div class="card-body"><p style="color:var(--text-secondary);margin:0">Industry packs unavailable: ' + escapeHtml(String(e.message || e)) + '</p></div></div>';
    targets.forEach(function (el) { el.innerHTML = msg; });
  }
}
async function loadIndustryPackPanel() { await ipackRefreshAll(); }
async function loadIndustryPackSettings() { await ipackRefreshAll(); }

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['industries'] = () => {
    return pageHeader('Industries', 'Activate the industry dashboard this account starts from') +
    '<div id="industryPackPanel"><div class="loading-wrap"><div class="spinner"></div> Loading business types...</div></div>' +
    '<div id="industriesPanel"><div class="loading-wrap"><div class="spinner"></div> Loading industries...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['industries'] = async () => { await loadIndustryPackPanel(); await loadIndustriesPanel(); };
