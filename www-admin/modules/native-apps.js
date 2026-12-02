/* CoreSwift ADMIN console module: native-apps
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


function showNativeConfigModal(appSlug, cfg) {
  const val = cfg ? JSON.stringify(cfg, null, 2) : '{\n  "base_url": "http://127.0.0.1:8080"\n}';
  showModal('Native App Config — ' + (appSlug || 'new app'),
    '<div class="form-group"><label>App Slug *</label><input type="text" id="naSlug" value="' + escapeHtmlAttr(appSlug || '') + '"' + (appSlug ? ' readonly' : '') + ' placeholder="adaswift"></div>' +
    '<div class="form-group"><label>Config (JSON)</label><textarea id="naConfig" rows="10" spellcheck="false" style="font-family:monospace">' + escapeHtml(val) + '</textarea></div>' +
    '<p class="form-hint">Stored in app_admin_configs; the native connector layer reads it at call time (base URL, tokens, feature flags).</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="native-app-config-save" onclick="saveNativeConfig()">Save Config</button>', true);
}

async function saveNativeConfig() {
  const slugEl = document.getElementById('naSlug');
  const cfgEl = document.getElementById('naConfig');
  const slug = slugEl ? slugEl.value.trim() : '';
  const raw = cfgEl ? cfgEl.value.trim() : '';
  if (!slug) { toast('App slug is required', 'error'); return; }
  let cfg;
  try { cfg = raw ? JSON.parse(raw) : {}; }
  catch(e) { toast('Config is not valid JSON', 'error'); return; }
  try {
    await API.call('PATCH', '/native/apps/admin/' + encodeURIComponent(slug), cfg);
    closeModal();
    toast('Config saved for ' + slug, 'success');
    if (TAB_LOADERS['native-apps']) TAB_LOADERS['native-apps']();
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}
TAB_RENDERERS['native-apps'] = () => {
    return pageHeader('Native App Connectors', 'Global config for the native connector layer (AdaSwift, FunnelSwift, ZaarHub, WorkflowSwift)',
      '<button class="btn btn-primary btn-sm" data-ops="native-app-config-set" onclick="showNativeConfigModal()">+ Set App Config</button>') +
    '<div id="nativeConfigsTable" data-ops="native-app-configs"><div class="loading-wrap"><div class="spinner"></div> Loading app configs...</div></div>';
  };

TAB_LOADERS['native-apps'] = async () => {
    const el = document.getElementById('nativeConfigsTable');
    if (!el) return;
    try {
      const data = await API.get('/native/apps/admin/configs');
      const configs = (data && data.admin_configs) || [];
      const rows = configs.map(c => {
        const cfg = JSON.stringify(c.config || {});
        const short = cfg.length > 90 ? cfg.slice(0, 90) + '…' : cfg;
        return [
          `<span class="badge badge-primary">${escapeHtml(c.app_slug || '—')}</span>`,
          `<code style="font-size:.75rem">${escapeHtml(short)}</code>`,
          escapeHtml(c.updated_at ? new Date(c.updated_at).toLocaleString() : '—'),
          `<button class="btn btn-ghost btn-xs" data-ops="native-app-config-edit" onclick='showNativeConfigModal(${JSON.stringify(c.app_slug || '')}, ${JSON.stringify(c.config || {})})'>Edit</button>`
        ];
      });
      el.innerHTML = dataTable(['App','Config','Updated',''], rows,
        'No native app configs stored yet — use “+ Set App Config” to add one (e.g. adaswift base URL).');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Native app configs endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
