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
    // GET /api/pipelines answers an ENVELOPE of WRAPPERS — {pipelines:[{pipeline:{…},stages:[…]}]}.
    // Reading `p.id` on the wrapper left every option value "undefined", so Save posted to
    // /api/pipelines/undefined/opportunities (measured live 2026-12-08: 400) and this form could
    // never create a deal. Unwrap exactly as the tenant shell does.
    const list=((r&&Array.isArray(r.pipelines))?r.pipelines:[]).map(x=>x.pipeline||x);
    opts=list.map(p=>'<option value="'+p.id+'">'+escapeHtml(p.name)+'</option>').join('');
    if(!opts) opts='<option value="">No pipeline yet — create one first</option>';
  }catch(e){ opts='<option value="">Could not load pipelines</option>'; }
  let copts='';
  try{
    const cr=await API.get('/companies');
    const cl=(cr&&Array.isArray(cr.companies))?cr.companies:[];
    copts=cl.map(c=>'<option value="'+escapeHtmlAttr(c.name)+'">').join('');
  }catch(e){ copts=''; }
  showModal('Add Deal',
    '<div class="form-group"><label>Deal Name</label><input type="text" id="newDealName"></div>'+
    '<div class="form-group"><label>Value</label><input type="number" id="newDealValue" step="0.01"></div>'+
    '<div class="form-group"><label>Pipeline</label><select id="newDealPipeline">'+opts+'</select></div>'+
    '<div class="form-group"><label>Company</label><input type="text" id="newDealCompany" list="newDealCompanyList" placeholder="Pick an existing company or type a new one"><datalist id="newDealCompanyList">'+copts+'</datalist></div>'+
    '<div class="form-group"><label>Person <span class="config-desc">(name and email)</span></label><input type="text" id="newDealContactName" placeholder="Full name" style="margin-bottom:6px"><input type="email" id="newDealContactEmail" placeholder="name@company.com"></div>',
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
    // WHO THE DEAL IS ABOUT (David, 2026-12-08): a typed company name is find-or-created by the
    // backend and a name+email becomes a contact, so a deal created here lands on that company's
    // page and counts toward that person instead of pointing at nobody.
    const coName=((document.getElementById('newDealCompany')||{}).value||'').trim();
    const coPerson=((document.getElementById('newDealContactName')||{}).value||'').trim();
    const coEmail=((document.getElementById('newDealContactEmail')||{}).value||'').trim();
    if(coName) body.company_name=coName;
    if(coPerson) body.contact_name=coPerson;
    if(coEmail) body.contact_email=coEmail;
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
      '<button class="btn btn-ghost btn-sm" onclick="showNewPipelineModal()">+ New Pipeline</button> ' +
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
          const stageList = Array.isArray(row.stages) ? row.stages : [];
          PIPE_CACHE[p.id] = { name: p.name, deals: opps.length };
          html += '<div class="card" style="margin-bottom:16px">' +
            '<div class="card-header">📈 ' + fh(p.name) +
              ' <span class="badge badge-primary">' + opps.length + ' deals</span> ' +
              '<span class="badge badge-success">' + won + ' won</span> ' +
              '<span class="badge badge-muted">' + open + ' open</span> ' +
              '<span class="badge badge-error">' + lost + ' lost</span>' +
              '<span style="float:right">' +
                '<button class="btn btn-ghost btn-sm" data-pipe="' + p.id + '" onclick="showRenamePipelineModal(this.dataset.pipe)">Rename</button> ' +
                '<button class="btn btn-danger btn-sm" data-pipe="' + p.id + '" data-deals="' + opps.length + '" onclick="showDeletePipelineModal(this.dataset.pipe, this.dataset.deals)">Delete</button>' +
              '</span>' +
            '</div><div class="card-body">' +
              (stageList.length
                ? '<div style="margin-bottom:10px">' + stageList.map(function (s) {
                    return '<span class="badge badge-muted" style="margin-right:4px">' + fh(s.name) + '</span>';
                  }).join('') + '</div>'
                : '') +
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
        html = '<div class="card"><div class="card-body"><div class="empty-state"><div class="empty-icon">📈</div><h3>No pipelines yet</h3><p>Use <strong>+ New Pipeline</strong> above to create your first one, then add deals to it.</p></div></div></div>';
      }
      pipelinesContentEl.innerHTML = html;
    } catch(e) {
      pipelinesContentEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Pipelines endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };

// ── PIPELINE MANAGEMENT (2026-12-07) ────────────────────────────────────────────────────────────
// The screen's own empty state told the operator to "create your first sales pipeline", but nothing
// on this page could create one: POST /api/pipelines, PATCH /api/pipelines/:id and
// DELETE /api/pipelines/:id had no control in this console at all (the tenant shell has its own
// board). A backend door with no UI is a defect, and since the delete door now REFUSES to remove a
// workspace's only pipeline, an operator with no control here could not act on that sentence either.
// These are the three doors, wired to the real routes and showing the server's own words on refusal.
let PIPE_CACHE = {};

function showNewPipelineModal(){
  showModal('New Pipeline',
    '<div class="form-group"><label>Name</label><input type="text" id="plNewName" placeholder="e.g. Enterprise Sales"></div>' +
    '<div class="form-group"><label>Description (optional)</label><input type="text" id="plNewDesc" placeholder="What kind of deals this pipeline tracks"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="plNewSave" onclick="createPipelineFromModal()">Create Pipeline</button>');
}

async function createPipelineFromModal(){
  const name = ((document.getElementById('plNewName') || {}).value || '').trim();
  const desc = ((document.getElementById('plNewDesc') || {}).value || '').trim();
  if (!name) { toast('Pipeline name is required', 'error'); return; }
  const btn = document.getElementById('plNewSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Creating...'; }
  try {
    await API.post('/pipelines', { name: name, description: desc || null });
    closeModal();
    toast('Pipeline created', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['pipelines']) TAB_LOADERS['pipelines']();
  } catch (e) {
    toast('Could not create pipeline: ' + planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Create Pipeline'; }
  }
}

async function showRenamePipelineModal(id){
  let row = PIPE_CACHE[id];
  if (!row) {
    try {
      const fresh = famList(await API.get('/pipelines'), 'pipelines');
      const hit = fresh.map(function (r) { return r.pipeline || r; }).find(function (p) { return p.id === id; });
      row = hit ? { name: hit.name, deals: 0 } : null;
    } catch (_) { row = null; }
  }
  if (!row) { toast('That pipeline is no longer on this account', 'error'); return; }
  showModal('Rename Pipeline',
    '<div class="form-group"><label>Name</label><input type="text" id="plRenameName" value="' + escapeHtml(row.name) + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="plRenameSave" data-pipe="' + id + '" onclick="renamePipeline(this.dataset.pipe)">Save</button>');
}

async function renamePipeline(id){
  const name = ((document.getElementById('plRenameName') || {}).value || '').trim();
  if (!name) { toast('Pipeline name is required', 'error'); return; }
  const btn = document.getElementById('plRenameSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Saving...'; }
  try {
    await API.patch('/pipelines/' + encodeURIComponent(id), { name: name });
    closeModal();
    toast('Pipeline renamed', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['pipelines']) TAB_LOADERS['pipelines']();
  } catch (e) {
    toast('Could not rename pipeline: ' + planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Save'; }
  }
}

function showDeletePipelineModal(id, deals){
  const row = PIPE_CACHE[id] || { name: 'this pipeline', deals: 0 };
  const n = Number(deals !== undefined ? deals : row.deals) || 0;
  if (n > 0) {
    // Deleting a pipeline takes its deals with it (opportunities.pipeline_id cascades), so the honest
    // answer is to say what would be lost and send the operator to the deals first — never to destroy
    // a customer's records behind a confirm dialog.
    showModal('Remove Pipeline',
      '<p style="margin:0 0 8px"><strong>' + escapeHtml(row.name) + '</strong> still holds ' + n +
        ' deal' + (n === 1 ? '' : 's') + ', and removing the pipeline would remove them.</p>' +
      '<p style="margin:0;color:var(--text-secondary)">Move or delete those deals first, then the pipeline can be removed.</p>',
      '<button class="btn btn-primary" onclick="closeModal()">Got it</button>');
    return;
  }
  showModal('Remove Pipeline',
    '<p style="margin:0">Delete <strong>' + escapeHtml(row.name) + '</strong>? This cannot be undone.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-danger" id="plDeleteGo" data-pipe="' + id + '" onclick="deletePipelineNow(this.dataset.pipe)">Delete Pipeline</button>');
}

async function deletePipelineNow(id){
  const btn = document.getElementById('plDeleteGo');
  if (btn) { btn.disabled = true; btn.textContent = 'Deleting...'; }
  try {
    await API.del('/pipelines/' + encodeURIComponent(id));
    closeModal();
    toast('Pipeline removed', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['pipelines']) TAB_LOADERS['pipelines']();
  } catch (e) {
    // The server's own sentence is the message (e.g. "This is your only pipeline …"): show it,
    // never a generic transport string.
    toast(planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Delete Pipeline'; }
  }
}
