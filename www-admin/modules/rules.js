/* CoreSwift ADMIN console module: rules
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddRuleModal(){ showModal('New Rule', '<div class="form-group"><label>Rule Name</label><input type="text" id="newRuleName"></div><div class="form-group"><label>Trigger</label><select id="newRuleTrigger"><option value="TagAdded">Tag added</option><option value="TagRemoved">Tag removed</option><option value="StageChanged">Deal stage changed</option><option value="ScoreChanged">Lead score changed</option><option value="ListAdded">Added to a list</option><option value="ListRemoved">Removed from a list</option></select></div><div class="form-group"><label>Action</label><select id="newRuleAction"><option value="send_email">Send email</option><option value="send_sms">Send SMS</option><option value="AddToList">Add to list</option><option value="MovePipeline">Move in pipeline</option><option value="NotifyUser">Notify a user</option><option value="Webhook">Call a webhook</option></select></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newRuleCreate" onclick="createAutomationRule()">Create Rule</button>'); }
// Wired to the real backend (POST /api/automation/rules -> src/automation/handlers.rs::create_rule).
// This control used to close the modal and toast "Rule created" with NO request, so the operator was
// told an automation existed while automation_rules held nothing. The Trigger/Action selects carry the
// engine's OWN vocabulary given in src/automation/handlers.rs::create_rule (trigger_type is validated
// against TagAdded/TagRemoved/StageChanged/ScoreChanged/ListAdded/ListRemoved; action_type against
// AddTag/RemoveTag/MovePipeline/AddToList/RemoveFromList/Webhook/NotifyUser/send_email/send_sms), so the
// old human labels ("Contact created" / "Create task") matched no accepted value and were refused.
// Body: {name (required), trigger_type, trigger_config:{}, action_type, action_config:{}}; POST answers
// 201 with the created rule. The panel refreshes from TAB_LOADERS['rules'].
async function createAutomationRule(){
  const name=((document.getElementById('newRuleName')||{}).value||'').trim();
  const trigger_type=((document.getElementById('newRuleTrigger')||{}).value||'').trim();
  const action_type=((document.getElementById('newRuleAction')||{}).value||'').trim();
  if(!name){ toast('Rule name is required','error'); return; }
  if(!trigger_type||!action_type){ toast('A trigger and an action are required','error'); return; }
  const btn=document.getElementById('newRuleCreate');
  if(btn){ btn.disabled=true; btn.textContent='Creating...'; }
  try {
    await API.post('/automation/rules', { name: name, trigger_type: trigger_type, trigger_config: {}, action_type: action_type, action_config: {} });
    closeModal();
    toast('Rule created','success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['rules']) TAB_LOADERS['rules']();
  } catch(e){
    toast('Could not create rule: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Create Rule'; }
  }
}
// Live list for the Automation Rules panel. GET /api/automation/rules answers
// {"rules":[{name,trigger_type,action_type,is_active,...}]} (src/automation/handlers.rs::list_rules).
async function loadRulesTab(){
  const el=document.getElementById('rulesList');
  if(!el) return;
  try {
    const rules=famList(await API.get('/automation/rules'), 'rules');
    let rows=[];
    if(Array.isArray(rules)) rows=rules.map(r=>{
      return '<div class="config-item"><div class="config-info"><div class="config-label">'+escapeHtml(r.name||'\u2014')+'</div><div class="config-desc">'+escapeHtml(String(r.trigger_type||''))+' \u2192 '+escapeHtml(String(r.action_type||''))+(r.is_active===false?' \u00b7 inactive':'')+'</div></div></div>';
    });
    el.innerHTML=rows.length?('<div class="config-list">'+rows.join('')+'</div>'):'<p style="color:var(--text-secondary)">No rules yet. Use &ldquo;+ New Rule&rdquo;.</p>';
  } catch(e){
    // 402 = the plan gate on GET /api/automation/rules (measured live 2026-10-16: the server answers
    // "Automations is not available on your current plan. Upgrade to access it."). Printing e.message
    // raw showed the operator the internal words "Payment required" instead of the limit.
    el.innerHTML = (e && e.planGate)
      ? '<p style="color:var(--text-secondary)">🔒 '+escapeHtml(planGateText(e))+'</p>'
      : '<p style="color:var(--text-secondary)">Rules unavailable: '+escapeHtml(planGateText(e))+'</p>';
  }
}
TAB_RENDERERS['rules'] = () => {
    return pageHeader('Automation Rules', 'IF-THIS-THEN-THAT automation engine',
      '<button class="btn btn-primary btn-sm" onclick="showAddRuleModal()">+ New Rule</button>') +
    '<div id="rulesContent">' +
      card('How It Works', '<p style="color:var(--text-secondary);margin-bottom:12px">Create powerful automations with a simple trigger → action model.</p>' +
        '<div class="grid-2" style="margin-top:12px">' +
          '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)"><strong>📥 Triggers</strong><br><small style="color:var(--text-secondary)">Tag added, tag removed, deal stage changed, lead score changed, added to a list, removed from a list</small></div>' +
          '<div style="background:var(--bg-secondary);padding:14px;border-radius:var(--radius);border:1px solid var(--border)"><strong>📤 Actions</strong><br><small style="color:var(--text-secondary)">Send email, send SMS, add to list, move in pipeline, notify a user, call a webhook</small></div>' +
        '</div>', '') +
      '<br>' +
      card('Rules', '<div id="rulesList"><div class="loading-wrap"><div class="spinner"></div> Loading rules...</div></div>', '') +
    '</div>';
  };

TAB_LOADERS['rules'] = async () => { await loadRulesTab(); };
