/* CoreSwift console module: analytics
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- ANALYTICS
function analyticsShell() {
  return pageHeader('Analytics', 'Live counts from the analytics endpoints') +
    '<div id="anContent"><div class="loading-wrap"><div class="spinner"></div> Loading analytics...</div></div>';
}
async function loadAnalyticsTab() {
  const el = document.getElementById('anContent');
  if (!el) return;
  try {
    const contacts = await API.get('/analytics/contacts');
    const pipes = famList(await API.get('/analytics/pipelines'), 'pipelines');
    const scores = famList(await API.get('/analytics/scores'), 'distribution');
    const tags = famList(await API.get('/analytics/tags'), 'tags');
    let h = '<div class="stats-grid">' +
      '<div class="stat-card accent"><div class="stat-icon">👥</div><div class="stat-value">' + (contacts.total_contacts || 0) + '</div><div class="stat-label">Contacts</div></div>' +
      '<div class="stat-card"><div class="stat-icon">🆙</div><div class="stat-value">' + (contacts.contacts_with_opportunities || 0) + '</div><div class="stat-label">With deals</div></div>' +
      '<div class="stat-card"><div class="stat-icon">🏷️</div><div class="stat-value">' + (contacts.contacts_with_tags || 0) + '</div><div class="stat-label">Tagged</div></div>' +
      '<div class="stat-card"><div class="stat-icon">🎯</div><div class="stat-value">' + (contacts.tagged_percentage || 0) + '%</div><div class="stat-label">Tag coverage</div></div>' +
      '</div>';
    h += card('Pipeline performance', dataTable(['Pipeline', 'Total', 'Open', 'Won', 'Lost'],
      pipes.map(function (p) { return [fh(p.pipeline_name), p.total, p.open, p.won, p.lost]; }),
      'No pipelines to analyse yet.'), '');
    h += '<br>' + card('Score distribution', dataTable(['Category', 'Contacts'],
      scores.map(function (s) { return [fh(s[0]), s[1]]; }), 'No scored contacts yet.'), '');
    h += '<br>' + card('Tag usage', dataTable(['Tag', 'Category', 'Assignments'],
      tags.map(function (t) { return [fh(t[1]), fh(t[2]), (typeof t[3] === 'number' ? t[3] : '—')]; }), 'No tag assignments yet.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Analytics', e); }
}
TAB_RENDERERS['analytics'] = analyticsShell;
TAB_LOADERS['analytics'] = loadAnalyticsTab;