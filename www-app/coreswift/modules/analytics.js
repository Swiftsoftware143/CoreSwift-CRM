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
    // The /api/v1 routes (kanban t_21b29b36) — the SAME handlers, mounted where a workspace's issued
    // key is a credential too, so every number this screen shows is also readable by a CEO's agent.
    const contacts = await API.get('/v1/analytics/contacts');
    const pipes = famList(await API.get('/v1/analytics/pipelines'), 'pipelines');
    const scores = famList(await API.get('/v1/analytics/scores'), 'distribution');
    const tags = famList(await API.get('/v1/analytics/tags'), 'tags');
    let autos = { rules: [], sequences: [], rule_channels: {} };
    try { autos = await API.get('/v1/analytics/automations'); } catch (_) { autos = { rules: [], sequences: [], rule_channels: {} }; }
    let attributed = [];
    try { attributed = famList(await API.get('/v1/analytics/attribution'), 'sequences'); } catch (_) { attributed = []; }
    const rules = Array.isArray(autos.rules) ? autos.rules : [];
    const seqs = Array.isArray(autos.sequences) ? autos.sequences : [];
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
    // Per-tag usage: which words the account actually applies (deleted contacts are not counted).
    h += '<br>' + card('Tag usage', dataTable(['Tag', 'Category', 'Assignments'],
      tags.map(function (t) { return [fh(t[1]), fh(t[2]), (typeof t[3] === 'number' ? t[3] : '—')]; }), 'No tag assignments yet.'), '');
    // Per-automation view (kanban t_21b29b36): what each rule did, then what each sequence did.
    h += '<br>' + card('Automation performance — rules', dataTable(
      ['Rule', 'When', 'Then', 'Channel', 'State', 'Executions', 'Scheduled', 'Completed', 'Last run'],
      rules.map(function (r) {
        return [ '<strong>' + fh(r.name) + '</strong>', fh(r.trigger_type), fh(r.action_type), fh(r.channel),
          r.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">off</span>',
          String(r.executions || 0), String(r.scheduled || 0), String(r.completed || 0),
          r.last_executed_at ? new Date(r.last_executed_at).toLocaleString() : 'never' ];
      }), 'No automation rules yet — build one on the Automation tab.'), '');
    h += '<br>' + card('Automation performance — sequences', dataTable(
      ['Sequence', 'State', 'Enrolled', 'Active', 'Completed', 'Goal exits', 'Conversion', 'Opt-outs', 'Opt-out rate'],
      seqs.map(function (s) {
        return [ '<strong>' + fh(s.name) + '</strong>', fh(s.status), String(s.enrolled || 0), String(s.active || 0),
          String(s.completed || 0), String(s.goal_exits || 0), (s.conversion_pct || 0) + '%',
          String(s.opt_outs || 0), (s.opt_out_rate || 0) + '%' ];
      }), 'No email sequences yet — build one on the Campaigns tab.'), '');
    // Revenue per sequence, where the source event carries a value.
    h += '<br>' + card('Revenue per sequence', dataTable(
      ['Sequence', 'Currency', 'Deals', 'Won', 'Value (all)', 'Value (won)'],
      attributed.map(function (a) {
        const money = function (v) { const n = Number(v || 0); return (a.currency || '') + ' ' + n.toLocaleString(undefined, { maximumFractionDigits: 2 }); };
        return [ '<strong>' + fh(a.sequence) + '</strong>', fh(a.currency || '—'), String(a.deals || 0),
          String(a.won_deals || 0), money(a.value_total), money(a.value_won) ];
      }), 'No deals carry a value yet, so there is no revenue to attribute.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Analytics', e); }
}
TAB_RENDERERS['analytics'] = analyticsShell;
TAB_LOADERS['analytics'] = loadAnalyticsTab;