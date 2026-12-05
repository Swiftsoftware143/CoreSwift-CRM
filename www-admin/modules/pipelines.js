/* CoreSwift ADMIN console module: pipelines
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
// A deal's value is stored WITH its own currency (multi-currency is core, David 2026-11-20), so a
// single '$' prefix is a lie for every EUR/GBP deal. The Deals screen was fixed (commit 8e3a2aa) but
// this one — the Sales group's "Pipelines & Deals" screen — still printed '$' for every row. Render
// the row's own currency; a row with no stored currency means the workspace default (USD).
function pipeMoney(v, cur) {
  if (v === null || v === undefined) return '\u2014';
  const code = String(cur || 'USD').toUpperCase();
  try {
    return new Intl.NumberFormat(undefined, { style: 'currency', currency: code, maximumFractionDigits: 2 }).format(Number(v));
  } catch (_) {
    return code + ' ' + Number(v).toLocaleString();
  }
}

async function showAddDealModal(){
  let opts='';
  try{
    const r=await API.get('/pipelines');
    const list=(r&&Array.isArray(r.pipelines))?r.pipelines:[];
    opts=list.map(p=>'<option value="'+p.id+'">'+escapeHtml(p.name)+'</option>').join('');
    if(!opts) opts='<option value="">No pipeline yet — create one first</option>';
  }catch(e){ opts='<option value="">Could not load pipelines</option>'; }
  showModal('Add Deal',
    '<div class="form-group"><label>Deal Name</label><input type="text" id="newDealName"></div>'+
    '<div class="form-group"><label>Value</label><input type="number" id="newDealValue" step="0.01"></div>'+
    '<div class="form-group"><label>Pipeline</label><select id="newDealPipeline">'+opts+'</select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newDealCreate" onclick="createDeal()">Save</button>');
}
// Wired to the real backend: POST /api/pipelines/:pipeline_id/opportunities
// (src/pipelines/opportunity.rs::create). This control used to close the modal and toast "Deal added"
// WITHOUT issuing any request, so the operator was told a deal existed while the pipeline held nothing.
// The Pipeline select is fed live from GET /api/pipelines (src/pipelines/handlers.rs::list); the backend
// places the deal on that pipeline's first stage. Body {name (required), value?}. The board refreshes
// from TAB_LOADERS['pipelines'] (loadPipelinesTab -> GET /api/pipelines/:id/opportunities).
async function createDeal(){
  const name=((document.getElementById('newDealName')||{}).value||'').trim();
  const valueRaw=((document.getElementById('newDealValue')||{}).value||'').trim();
  const pid=((document.getElementById('newDealPipeline')||{}).value||'').trim();
  if(!name){ toast('Deal name is required','error'); return; }
  if(!pid){ toast('Create a pipeline first','error'); return; }
  const btn=document.getElementById('newDealCreate');
  if(btn){ btn.disabled=true; btn.textContent='Saving...'; }
  try {
    const body={ name: name };
    if(valueRaw!==''){ const v=parseFloat(valueRaw); if(!isFinite(v)){ toast('Value must be a number','error'); if(btn){ btn.disabled=false; btn.textContent='Save'; } return; } body.value=v; }
    await API.post('/pipelines/'+encodeURIComponent(pid)+'/opportunities', body);
    closeModal();
    toast('Deal added','success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['pipelines']) TAB_LOADERS['pipelines']();
  } catch(e){
    toast('Could not add deal: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Save'; }
  }
}
TAB_RENDERERS['pipelines'] = () => {
    return pageHeader('Pipelines & Deals', 'Track deals through your sales pipeline',
      '<button class="btn btn-primary btn-sm" onclick="showAddDealModal()">+ Add Deal</button>') +
    '<div id="pipelinesContent"><div class="loading-wrap"><div class="spinner"></div> Loading pipelines...</div></div>';
  };

TAB_LOADERS['pipelines'] = async () => {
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
                '<td>' + pipeMoney(o.value, o.currency) + '</td>' +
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
