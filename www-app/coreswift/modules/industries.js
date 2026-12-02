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
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['industries'] = () => {
    return pageHeader('Industries', 'Activate the industry dashboard this account starts from') +
    '<div id="industriesPanel"><div class="loading-wrap"><div class="spinner"></div> Loading industries...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['industries'] = async () => { await loadIndustriesPanel(); };
