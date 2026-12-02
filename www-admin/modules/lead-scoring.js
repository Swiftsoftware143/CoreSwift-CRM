/* CoreSwift ADMIN console module: lead-scoring
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddScoreRuleModal(){ showModal('Add Scoring Criterion', '<div class="form-group"><label>Criterion Name</label><input type="text" id="newScoreName"></div><div class="form-group"><label>Points</label><input type="number" id="newScorePoints" value="5"></div><div class="form-group"><label>Trigger</label><select id="newScoreTrigger"><option value="email.opened">Email Opened</option><option value="email.clicked">Link Clicked</option><option value="form_submit">Form Submitted</option><option value="web_visit">Website Visit</option><option value="deal_closed">Deal Closed</option><option value="call.booked">Booked Call</option></select></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newScoreCreate" onclick="createScoreRule()">Add</button>'); }
// Wired to POST /api/scoring/rules (src/scoring/handlers.rs::create_rule). This control used to close
// the modal and toast "Criterion added" with NO request, so the operator was told a scoring rule
// existed while score_rules held nothing. Body: {name (required), event_type (required), points (i32),
// direction ('add'|'subtract', defaults 'add')}; POST answers 201 with the created rule. The Trigger
// select now carries the event_type VALUES this app's own score_rules already use (email.opened,
// email.clicked, form_submit, web_visit, deal_closed, call.booked) instead of human labels that matched
// no emitted event, so a criterion created here is consistent with the ones the engine evaluates. The
// list refreshes from TAB_LOADERS['lead-scoring'] -> GET /api/scoring/rules.
async function createScoreRule(){
  const name=((document.getElementById('newScoreName')||{}).value||'').trim();
  const points=parseInt(((document.getElementById('newScorePoints')||{}).value||'5'),10);
  const eventType=((document.getElementById('newScoreTrigger')||{}).value||'').trim();
  if(!name){ toast('Criterion name is required','error'); return; }
  if(!eventType){ toast('A trigger is required','error'); return; }
  if(!isFinite(points)){ toast('Points must be a number','error'); return; }
  const btn=document.getElementById('newScoreCreate');
  if(btn){ btn.disabled=true; btn.textContent='Adding...'; }
  try {
    await API.post('/scoring/rules', { name: name, event_type: eventType, points: points, direction: 'add' });
    closeModal();
    toast('Criterion added','success');
    if (TAB_LOADERS['lead-scoring']) TAB_LOADERS['lead-scoring']();
  } catch(e){
    toast('Could not add criterion: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Add'; }
  }
}
// Live list for the Lead Scoring panel. GET /api/scoring/rules answers {"rules":[{name,event_type,
// points,direction,is_active,...}]} (src/scoring/handlers.rs::list_rules).
async function loadScoringTab(){
  const el=document.getElementById('scoringRules');
  if(!el) return;
  try {
    const rules=famList(await API.get('/scoring/rules'), 'rules');
    let rows=[];
    if(Array.isArray(rules)) rows=rules.map(r=>{
      const pts=Number(r.points)||0;
      const sign=pts>=0?'+':'';
      const badge=pts>=0?'badge-primary':'badge-muted';
      return '<div class="config-item"><div class="config-info"><div class="config-label">'+escapeHtml(r.name||'—')+'</div><div class="config-desc">'+escapeHtml(String(r.event_type||''))+(r.is_active===false?' · inactive':'')+'</div></div><span class="badge '+badge+'">'+sign+pts+' pts</span></div>';
    });
    el.innerHTML=rows.length?('<div class="config-list">'+rows.join('')+'</div>'):'<p style="color:var(--text-secondary)">No criteria yet. Use &ldquo;+ Add Criterion&rdquo;.</p>';
  } catch(e){
    // 402 = the plan gate on GET /api/scoring/rules (measured live 2026-10-16: the server answers
    // "AI scoring is not available on your current plan. Upgrade to access it.").
    el.innerHTML = (e && e.planGate)
      ? '<p style="color:var(--text-secondary)">🔒 '+escapeHtml(planGateText(e))+'</p>'
      : '<p style="color:var(--text-secondary)">Scoring rules unavailable: '+escapeHtml(planGateText(e))+'</p>';
  }
}
TAB_RENDERERS['lead-scoring'] = () => {
    return pageHeader('Lead Scoring', 'Score leads based on behavior and attributes',
      '<button class="btn btn-primary btn-sm" onclick="showAddScoreRuleModal()">+ Add Criterion</button>') +
    '<p style="color:var(--text-secondary);margin-bottom:16px">Define scoring criteria. Leads accumulate points based on their actions and profile attributes.</p>' +
    '<div id="scoringContent">' +
      // The list is LIVE from TAB_LOADERS['lead-scoring'] -> GET /api/scoring/rules. It used to be
      // four hardcoded rows that described criteria the tenant may not own, with a "Save Criteria"
      // button that carried NO onclick at all (a dead control). Both are gone (kanban t_cron_20261007c).
      card('Score Criteria', '<div id="scoringRules"><div class="loading-wrap"><div class="spinner"></div> Loading criteria...</div></div>', '') +
      '<br>' +
      // The bands below are the scoring engine's OWN category boundaries
      // (src/scoring/models.rs::score_category: <=39 interested, <=69 qualified, <=89 hot, else
      // 'sold'). The card used to show invented bands (Cold 0-20 / Warm 21-50 / Hot 51+) that
      // matched neither the engine's cut-offs nor its vocabulary, so it told every operator a
      // false scale (kanban t_cron_20261007c).
      card('Score Thresholds', '' +
        '<div class="config-list">' +
          '<div class="config-item"><div class="config-info"><div class="config-label">Interested</div><div class="config-desc">0–39 points</div></div><span class="badge badge-muted">interested</span></div>' +
          '<div class="config-item"><div class="config-info"><div class="config-label">Qualified</div><div class="config-desc">40–69 points</div></div><span class="badge badge-warning">qualified</span></div>' +
          '<div class="config-item"><div class="config-info"><div class="config-label">Hot</div><div class="config-desc">70–89 points</div></div><span class="badge badge-success">hot</span></div>' +
          '<div class="config-item"><div class="config-info"><div class="config-label">Sold</div><div class="config-desc">90+ points</div></div><span class="badge badge-primary">sold</span></div>' +
        '</div>', '') +
    '</div>';
  };

TAB_LOADERS['lead-scoring'] = async () => { await loadScoringTab(); };
