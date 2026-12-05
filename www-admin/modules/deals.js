/* CoreSwift ADMIN console module: deals
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
// A deal's value is stored WITH its own currency (multi-currency is core, David 2026-11-20),
// so a single '$' prefix is a lie for every EUR/GBP workspace: render the row's own currency.
function dealMoney(v, cur) {
  if (v === null || v === undefined) return '—';
  const code = String(cur || 'USD').toUpperCase();
  try {
    return new Intl.NumberFormat(undefined, { style: 'currency', currency: code, maximumFractionDigits: 2 }).format(Number(v));
  } catch (_) {
    return code + ' ' + Number(v).toLocaleString();
  }
}
TAB_RENDERERS['deals'] = () => {
    return pageHeader('Pipelines & Deals', 'Track deals through your sales pipeline',
      '<button class="btn btn-primary btn-sm" onclick="showAddDealModal()">+ Add Deal</button>') +
    '<div id="pipelinesContent"><div class="loading-wrap"><div class="spinner"></div> Loading pipelines...</div></div>';
  };
TAB_LOADERS['deals'] = async () => {
    const pipelinesContentEl = document.getElementById('pipelinesContent');
    if (!pipelinesContentEl) return;
    try {
      // GET /api/pipelines answers an ENVELOPE of WRAPPERS — {pipelines:[{pipeline:{…},stages:[…]}]} —
      // and each pipeline's deals live behind their own route. This reader tested Array.isArray() on the
      // envelope and then read a nested `deals` key the route has never returned, so the tab painted
      // "No pipelines yet" for every tenant and its deal table could never hold a row. The unwrap, the
      // wrapper hop, the opportunities read and the three counters are the TENANT shell's own
      // (nginx/www-app/coreswift/index.html loadPipelinesTab), copied expression-for-expression.
      const pipes = famList(await API.get('/pipelines'), 'pipelines');
      let html = '';
      if (pipes.length > 0) {
        for (const row of pipes) {
          const p = row.pipeline || row;
          let opps = [];
          try { opps = famList(await API.get('/pipelines/' + p.id + '/opportunities?per_page=50'), 'opportunities'); } catch (_) {}
          const won = opps.filter(function (o) { return o.is_won; }).length;
          const lost = opps.filter(function (o) { return o.is_lost; }).length;
          const open = opps.length - won - lost;
          html += '<div class="card" style="margin-bottom:16px">' +
            '<div class="card-header">📈 ' + fh(p.name) +
              ' <span class="badge badge-primary">' + opps.length + ' deals</span> ' +
              '<span class="badge badge-success">' + won + ' won</span> ' +
              '<span class="badge badge-muted">' + open + ' open</span> ' +
              '<span class="badge badge-error">' + lost + ' lost</span>' +
            '</div><div class="card-body">' +
              '<div class="table-wrap"><table>' +
                '<thead><tr><th>Deal</th><th>Value</th><th>Probability</th></tr></thead><tbody>';
          if (opps.length === 0) {
            html += '<tr><td colspan="3" style="text-align:center;color:var(--text-muted)">No deals in this pipeline</td></tr>';
          } else {
            opps.forEach(o => {
              // The old Contact and Stage columns are gone rather than re-fed: the opportunity row
              // carries contact_id/stage_id, not names, and GET /api/pipelines has never returned a
              // nested `deals` key — both cells were fed by keys that do not exist (t_4b1081bf's rule:
              // a cell fed by a key the route never returns is a lie; removal is the honest arm).
              html += '<tr>' +
                '<td>' + fh(o.name) + '</td>' +
                '<td>' + dealMoney(o.value, o.currency) + '</td>' +
                '<td>' + (o.probability !== null && o.probability !== undefined ? o.probability + '%' : '—') + '</td>' +
              '</tr>';
            });
          }
          html += '</tbody></table></div></div></div>';
        }
      } else {
        html = '<div class="card"><div class="card-body"><div class="empty-state"><div class="empty-icon">📈</div><h3>No pipelines yet</h3><p>Create your first sales pipeline to start tracking deals.</p></div></div></div>';
      }
      pipelinesContentEl.innerHTML = html;
    } catch(e) {
      pipelinesContentEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Pipelines endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
