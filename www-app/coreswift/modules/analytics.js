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
    // SALE TRACKING (Card 3): the revenue report in three views — by campaign, by tracked link and
    // by automation — each with the sales and the list of sales behind the number.
    try { const sc = await salesAttributionCard(); if (sc) h += '<br>' + sc; } catch (_) {}
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Analytics', e); }
}
TAB_RENDERERS['analytics'] = analyticsShell;
TAB_LOADERS['analytics'] = loadAnalyticsTab;

// ---------------------------------------------------------------- SALE TRACKING (Card 3)
// Which campaign, tracked link and automation each WON DEAL is credited to, with the earlier
// touches that helped. Nothing is sent from this screen.
function salesAttrMoney(cur, v) {
  const n = Number(v || 0);
  return String(cur || '') + ' ' + n.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}
function salesAttrTouchLine(t) {
  const bits = [];
  if (t.campaign_name) bits.push('campaign "' + fh(t.campaign_name) + '"');
  if (t.link_label) bits.push('link "' + fh(t.link_label) + '"');
  if (t.automation_name) bits.push('automation "' + fh(t.automation_name) + '"');
  if (t.step_label) bits.push(fh(t.step_label));
  const what = bits.length ? bits.join(' · ') : 'tracked link click';
  return (t.credited ? '<strong>Credited</strong> — ' : '') + what +
    ' <span style="color:var(--text-muted)">' + new Date(t.clicked_at).toLocaleString() + '</span>';
}
function salesAttrSaleHtml(s) {
  const c = s.credited_to || {};
  let h = '<li style="margin-bottom:8px"><strong>' + fh(s.name || 'Won deal') + '</strong> — ' + salesAttrMoney(s.currency, s.revenue);
  if (s.refunded) h += ' <span class="badge badge-muted">refunded</span>';
  h += ' <span style="color:var(--text-muted)">' + fh(s.contact_name || s.contact_email || 'no contact') + ' · won ' + new Date(s.occurred_at).toLocaleDateString() + '</span>';
  h += '<div>Credited to: <strong>' + fh(c.label || 'Unknown') + '</strong>';
  if (s.basis === 'utm_only') h += ' <span class="badge badge-muted">UTM only</span>';
  if (s.basis === 'unknown') h += ' <span class="badge badge-muted">Unknown</span>';
  if (c.clicked_at) h += ' <span style="color:var(--text-muted)">clicked ' + new Date(c.clicked_at).toLocaleString() + '</span>';
  h += '</div>';
  const touches = s.touches || [];
  if (touches.length) {
    h += '<div style="color:var(--text-muted)">Touches in the ' + (s.window_days || 90) + '-day window (newest first):</div><ul style="margin:2px 0 0 16px;padding:0">' +
      touches.map(function (t) { return '<li>' + salesAttrTouchLine(t) + '</li>'; }).join('') + '</ul>';
  }
  return h + '</li>';
}
function salesAttrViewHtml(d) {
  const cur = (d && Array.isArray(d.currencies)) ? d.currencies : [];
  if (!cur.length) return '<p style="color:var(--text-secondary);margin:8px 0 0">No won deals yet — this report fills in when a deal is marked won.</p>';
  let h = '';
  cur.forEach(function (c) {
    h += '<div style="margin-top:10px"><strong>' + fh(c.currency) + '</strong> total: ' + String(c.sale_count) + (c.sale_count === 1 ? ' sale' : ' sales') + ', ' + salesAttrMoney(c.currency, c.revenue) + '</div>';
    h += dataTable(['Group', 'Sales', 'Revenue'], (c.groups || []).map(function (g) {
      let lab = '<strong>' + fh(g.label) + '</strong>';
      if (g.kind === 'utm_only') lab += ' <span class="badge badge-muted">UTM only</span>';
      if (g.kind === 'unknown') lab += ' <span class="badge badge-muted">Unknown</span>';
      if (g.kind === 'none') lab += ' <span class="badge badge-muted">the click named no campaign, link or automation</span>';
      return [lab, String(g.sale_count), salesAttrMoney(c.currency, g.revenue)];
    }), 'No sales in this currency yet.');
    (c.groups || []).forEach(function (g) {
      if (!g.sale_count) return;
      h += '<div style="margin:6px 0 2px;color:var(--text-muted)">Sales behind <strong>' + fh(g.label) + '</strong>:</div><ul style="margin:0 0 6px 16px;padding:0">' +
        (g.sales || []).map(salesAttrSaleHtml).join('') + '</ul>';
    });
  });
  const outside = (d && Array.isArray(d.paid_without_a_deal)) ? d.paid_without_a_deal : [];
  if (outside.length) {
    h += '<p style="color:var(--text-muted);margin:6px 0 0">Not counted here: ' + outside.map(function (o) {
      return String(o.purchases) + ' paid sale(s) recorded on a contact with no deal (' + salesAttrMoney(o.currency, o.revenue) + ')';
    }).join('; ') + '.</p>';
  }
  return h;
}
async function salesAttributionCard() {
  const view = window._salesAttrView || 'campaign';
  let d;
  try { d = await API.get('/v1/analytics/sales?view=' + view); } catch (_) { return ''; }
  const days = d.window_days || 90;
  function vbtn(v, label) {
    return '<button class="btn btn-sm ' + (v === view ? 'btn-primary' : 'btn-ghost') + '" onclick="salesAttrSetView(\'' + v + '\')">' + label + '</button>';
  }
  let h = '<div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">' +
    vbtn('campaign', 'By campaign') + vbtn('link', 'By tracked link') + vbtn('automation', 'By automation') +
    '<span style="color:var(--text-muted);margin-left:8px">Credit window</span>' +
    '<input id="salesAttrDays" type="number" min="1" max="3650" value="' + days + '" style="width:76px" aria-label="Credit window in days">' +
    '<span style="color:var(--text-muted)">days</span>' +
    '<button class="btn btn-sm btn-ghost" onclick="salesAttrSaveWindow()">Save</button>' +
    '<span id="salesAttrMsg" style="color:var(--text-muted)"></span></div>';
  h += '<p style="color:var(--text-muted);margin:6px 0 0">Credit goes to the last tracked-link click in the ' + days + ' days before a deal is won (the first touch is saved too); with no click it says UTM only, and with neither, Unknown. A click inside an email from an automation or a campaign names that automation, step, link and campaign.</p>';
  h += '<div id="salesAttrBox">' + salesAttrViewHtml(d) + '</div>';
  return card('Sales — credited to campaign, tracked link or automation', h, '');
}
function salesAttrSetView(v) {
  window._salesAttrView = v;
  const el = document.getElementById('anContent');
  if (el) loadAnalyticsTab();
}
async function salesAttrSaveWindow() {
  const el = document.getElementById('salesAttrDays');
  const msg = document.getElementById('salesAttrMsg');
  const days = el ? parseInt(el.value, 10) : NaN;
  if (!(days >= 1 && days <= 3650)) { if (msg) msg.textContent = 'Enter 1 to 3650 days.'; return; }
  if (msg) msg.textContent = 'Saving…';
  try {
    const r = await API.call('PATCH', '/v1/analytics/sales/window', { days: days });
    if (msg) msg.textContent = 'Saved — credit window is ' + ((r && r.window_days) || days) + ' days.';
    loadAnalyticsTab();
  } catch (e) {
    if (msg) msg.textContent = (e && e.message) ? e.message : 'The window could not be saved.';
  }
}