/* CoreSwift ADMIN console module: email-admin
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ========== ROUND 7 — ADMIN OPS CONTROLS ==========
// Portfolio companies + cross-app sync + integration targets · native app configs ·
// private-email limits, retention and purge. Every control calls an EXISTING route:
//   GET    /api/admin/portfolio-companies           POST /api/portfolio
//   POST   /api/admin/portfolio-sync                GET|POST /api/portfolio/:id/targets
//   GET    /api/native/apps/admin/configs           PATCH    /api/native/apps/admin/:app_slug
//   GET    /api/private-email/admin/limits          GET|PATCH /api/private-email/admin/limits/:tenant_id/retention
//   POST   /api/private-email/admin/purge/run
let PE_TENANTS = [];

function peTenantOptions(selected) {
  if (!PE_TENANTS.length) return '<option value="">(no tenants returned)</option>';
  return '<option value="">— select tenant —</option>' + PE_TENANTS.map(t =>
    '<option value="' + escapeHtmlAttr(t.id) + '"' + (t.id === selected ? ' selected' : '') + '>' +
    escapeHtml(t.name || t.slug || t.id) + '</option>').join('');
}

function useTenantRetention(tenantId) {
  const sel = document.getElementById('peRetTenant');
  if (sel) sel.value = tenantId;
  loadRetentionForTenant();
}

async function loadRetentionForTenant() {
  const sel = document.getElementById('peRetTenant');
  const st = document.getElementById('peRetStatus');
  const daysEl = document.getElementById('peRetDays');
  if (!sel || !sel.value) { toast('Select a tenant first', 'warning'); return; }
  try {
    const r = await API.get('/private-email/admin/limits/' + encodeURIComponent(sel.value) + '/retention');
    if (daysEl && r && r.retention_days) daysEl.value = r.retention_days;
    if (st) st.textContent = 'Current retention: ' + ((r && r.retention_days) || '—') + ' days · last purge: ' + ((r && r.last_purged_at) || 'never');
  } catch(e) {
    if (st) st.textContent = 'Failed to load retention: ' + e.message;
  }
  // Catch-all is a PLAN entitlement (kanban t_6b54961b): the per-tenant limits report carries the
  // answer the inbound router uses. This is its console caller — without it the operator could only
  // learn an account's switch is being refused by curl, and the overrides table above is empty for
  // every workspace nobody has set retention on.
  refreshCatchAllStatus(sel.value);
}

async function refreshCatchAllStatus(tenantId) {
  const el = document.getElementById('peCatchAllStatus');
  if (!el || !tenantId) return;
  el.textContent = 'Catch-all: reading the plan…';
  try {
    const r = await API.get('/private-email/admin/limits/' + encodeURIComponent(tenantId));
    const stored = Number(r.catch_all_domains_enabled || 0);
    const off = Number(r.catch_all_domains_off_plan || 0);
    if (off > 0) {
      el.innerHTML = '<span class="badge badge-warning">off plan</span> ' + off + ' domain' +
        (off === 1 ? '' : 's') + ' still ' + (off === 1 ? 'carries' : 'carry') +
        ' the remembered switch, and every mail to an unknown address on ' +
        (off === 1 ? 'it is' : 'them is') + ' refused until the workspace is moved back to a plan that sells catch-all.';
    } else if (r.sells_catch_all) {
      el.innerHTML = '<span class="badge badge-success">included</span> this plan sells catch-all · ' +
        stored + ' domain' + (stored === 1 ? '' : 's') + ' with the switch on.';
    } else {
      el.innerHTML = '<span class="badge badge-muted">not on plan</span> this plan does not sell catch-all' +
        (stored ? ' · ' + stored + ' domain(s) holding a remembered switch that is refused' : '') + '.';
    }
  } catch (e) {
    el.textContent = 'Catch-all: could not read the plan — ' + e.message;
  }
}

async function saveRetentionForTenant() {
  const sel = document.getElementById('peRetTenant');
  const daysEl = document.getElementById('peRetDays');
  const st = document.getElementById('peRetStatus');
  if (!sel || !sel.value) { toast('Select a tenant first', 'warning'); return; }
  const days = parseInt(daysEl ? daysEl.value : '0', 10);
  if (!days || days < 30 || days > 3650) { toast('Retention must be between 30 and 3650 days', 'error'); return; }
  try {
    await API.call('PATCH', '/private-email/admin/limits/' + encodeURIComponent(sel.value) + '/retention', { retention_days: days });
    toast('Retention saved (' + days + ' days)', 'success');
    if (st) st.textContent = 'Saved — retention is now ' + days + ' days.';
    if (TAB_LOADERS['email-admin']) TAB_LOADERS['email-admin']();
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

function purgeConfirmWord() {
  const sel = document.getElementById('purgeScope');
  return (sel && sel.value) ? 'PURGE' : 'PURGE ALL';
}

function purgeConfirmCheck() {
  const word = purgeConfirmWord();
  const label = document.getElementById('purgeWord');
  if (label) label.textContent = word;
  const input = document.getElementById('purgeConfirm');
  if (input) input.placeholder = word;
  const typed = input ? input.value : '';
  const btn = document.getElementById('purgeRunBtn');
  if (btn) btn.disabled = typed.trim().toUpperCase() !== word;
}

function showPurgeModal(preselectTenantId) {
  showModal('🧨 Purge Expired Email Data',
    '<p style="color:var(--error);font-weight:600">Destructive and irreversible — email older than the retention window is deleted permanently.</p>' +
    '<div class="form-group"><label>Scope</label><select id="purgeScope" data-ops="pe-purge-scope" onchange="purgeConfirmCheck()">' +
      '<option value="">— all tenants (global purge) —</option>' + peTenantOptions(preselectTenantId) + '</select></div>' +
    '<p class="form-hint">Leave the scope empty to purge every tenant on the platform; pick one tenant to limit the run.</p>' +
    '<div class="form-group"><label>Type <code id="purgeWord">PURGE ALL</code> to unlock the button</label>' +
      '<input type="text" id="purgeConfirm" data-ops="pe-purge-confirm" oninput="purgeConfirmCheck()" placeholder="PURGE ALL"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-danger" id="purgeRunBtn" data-ops="pe-purge-run" disabled onclick="runPurge()">Run Purge</button>', true);
  purgeConfirmCheck();
}

async function runPurge() {
  const sel = document.getElementById('purgeScope');
  const input = document.getElementById('purgeConfirm');
  const tenantId = sel ? sel.value : '';
  if (((input ? input.value : '') || '').trim().toUpperCase() !== purgeConfirmWord()) {
    toast('Confirmation text does not match', 'error');
    return;
  }
  const btn = document.getElementById('purgeRunBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Purging...'; }
  try {
    const res = await API.post('/private-email/admin/purge/run', tenantId ? { tenant_id: tenantId } : {});
    closeModal();
    toast('Purge complete', 'success');
    showModal('Purge Result', '<pre style="white-space:pre-wrap;font-size:.8rem">' + escapeHtml(JSON.stringify(res, null, 2)) + '</pre>',
      '<button class="btn btn-primary" onclick="closeModal()">Close</button>');
    if (TAB_LOADERS['email-admin']) TAB_LOADERS['email-admin']();
  } catch(e) {
    toast('Purge failed: ' + e.message, 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Run Purge'; }
  }
}
TAB_RENDERERS['email-admin'] = () => {
    return pageHeader('Private Email Admin', 'Per-tenant email limits, data retention and purge controls',
      '<button class="btn btn-danger btn-sm" data-ops="pe-purge" onclick="showPurgeModal()">🧨 Run Purge</button>') +
    '<div id="peLimitsTable" data-ops="pe-limits"><div class="loading-wrap"><div class="spinner"></div> Loading tenant overrides...</div></div>' +
    '<br>' +
    card('Tenant Retention', '<div class="form-group"><label>Tenant</label><select id="peRetTenant" data-ops="pe-retention"></select></div>' +
      '<div class="form-group"><label>Retention (days, 30–3650)</label><input type="number" id="peRetDays" min="30" max="3650" value="365"></div>' +
      '<p class="form-hint" id="peRetStatus">Pick a tenant, press “Load Current”, then save. Saving creates the override row if the tenant has none.</p>' +
      '<p class="form-hint" id="peCatchAllStatus" data-ops="pe-catchall-status">Catch-all: pick a tenant to see whether its plan still sells it.</p>',
      '<button class="btn btn-secondary" data-ops="pe-retention-load" onclick="loadRetentionForTenant()">Load Current</button>' +
      '<button class="btn btn-primary" data-ops="pe-retention-save" onclick="saveRetentionForTenant()">Save Retention</button>') +
    '<br>' +
    card('🧨 Purge Expired Email Data', '<p style="color:var(--text-secondary)">Deletes private-email data older than each tenant’s retention window. Destructive and irreversible — the purge control always requires an explicit typed confirmation.</p>',
      '<button class="btn btn-danger" data-ops="pe-purge-open" onclick="showPurgeModal()">Open Purge Control</button>');
  };

TAB_LOADERS['email-admin'] = async () => {
    const el = document.getElementById('peLimitsTable');
    const sel = document.getElementById('peRetTenant');
    if (!el) return;
    try {
      if (!PE_TENANTS.length) {
        try {
          const td = await API.get('/admin/tenants');
          PE_TENANTS = (td && td.tenants) || [];
        } catch(_) { PE_TENANTS = []; }
      }
      if (sel) sel.innerHTML = peTenantOptions('');
      const data = await API.get('/private-email/admin/limits');
      const list = Array.isArray(data) ? data : ((data && data.limits) || []);
      const nameOf = id => {
        const t = PE_TENANTS.filter(x => x.id === id)[0];
        return t ? (t.name || t.slug || id) : id;
      };
      const nz = v => (v === null || v === undefined) ? '—' : v;
      // Catch-all is a PLAN entitlement, not a domain setting (kanban t_6b54961b): the inbound
      // router asks the plan at delivery time, so an account moved to a plan that does not sell it
      // keeps the remembered switch while every unmatched address is refused. This column is those
      // three answers, from the same helper the router uses — a table that only showed the stored
      // switch would read as "catch-all on" for an account whose mail is being dropped.
      const ca = r => {
        if (typeof r.sells_catch_all === 'undefined') return '—';
        const stored = r.catch_all_domains_enabled || 0;
        const off = r.catch_all_domains_off_plan || 0;
        if (off > 0) {
          return '<span class="badge badge-warning">off plan</span> ' + off +
            ' domain' + (off === 1 ? '' : 's') + ' refused';
        }
        return r.sells_catch_all
          ? 'included' + (stored ? ' · ' + stored + ' on' : '')
          : 'not on plan';
      };
      const rows = list.map(r => [
        escapeHtml(nameOf(r.tenant_id)),
        nz(r.retention_days) + ' days',
        escapeHtml(r.last_purged_at ? new Date(r.last_purged_at).toLocaleString() : 'never'),
        'domains ' + nz(r.max_domains) + ' · boxes ' + nz(r.max_mailboxes) + ' · aliases ' + nz(r.max_aliases_per_mailbox),
        ca(r),
        `<button class="btn btn-ghost btn-xs" data-ops="pe-retention-row" onclick="useTenantRetention('${r.tenant_id}')">Retention</button>` +
        `<button class="btn btn-ghost btn-xs" onclick="showPurgeModal('${r.tenant_id}')">Purge</button>`
      ]);
      el.innerHTML = dataTable(['Tenant','Retention','Last purge','Limit overrides','Catch-all',''], rows,
        'No per-tenant email limit overrides yet — set retention below to create one.');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Private-email admin endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
