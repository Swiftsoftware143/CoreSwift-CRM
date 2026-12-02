/* CoreSwift ADMIN console module: campaigns
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddCampaignModal(){ showModal('New Campaign', '<div class="form-group"><label>Campaign Name</label><input type="text" id="newCampaignName"></div><div class="form-group"><label>Description</label><textarea id="newCampaignDesc" rows="3"></textarea></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newCampaignCreate" onclick="createCampaign()">Create</button>'); }
// Wired to the real backend (POST /api/campaigns -> src/campaigns/handlers.rs::create).
// This control used to close the modal and toast "Campaign created" without issuing ANY request,
// so the operator was told a campaign existed while email_campaigns held nothing. Body:
// {name (required), description}; the response is {campaign:{...}} (new status 'draft') and the tab
// refreshes from TAB_LOADERS['campaigns'] -> GET /api/campaigns. The old modal's Type (Email/SMS)
// select was cosmetic — the backend creates EMAIL campaigns only — so it is replaced by Description,
// which is a real column the Campaigns table already renders.
async function createCampaign(){
  const name=((document.getElementById('newCampaignName')||{}).value||'').trim();
  const description=((document.getElementById('newCampaignDesc')||{}).value||'').trim();
  if(!name){ toast('Campaign name is required','error'); return; }
  const btn=document.getElementById('newCampaignCreate');
  if(btn){ btn.disabled=true; btn.textContent='Creating...'; }
  try {
    await API.post('/campaigns', { name: name, description: description || null });
    closeModal();
    toast('Campaign created','success');
    if (TAB_LOADERS['campaigns']) TAB_LOADERS['campaigns']();
  } catch(e){
    toast('Could not create campaign: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Create'; }
  }
}
TAB_RENDERERS['campaigns'] = () => {
    return pageHeader('Campaigns', 'Marketing campaigns and outreach',
      '<button class="btn btn-primary btn-sm" onclick="showAddCampaignModal()">+ New Campaign</button>') +
    '<div id="campaignsTable"><div class="loading-wrap"><div class="spinner"></div> Loading campaigns...</div></div>';
  };

TAB_LOADERS['campaigns'] = async () => {
    const campaignsTableEl = document.getElementById('campaignsTable');
    if (!campaignsTableEl) return;
    try {
      // GET /api/campaigns answers {campaigns:[…]} and a campaign row carries name/status/description/
      // created_at ONLY — no `type`, no `sent_count`/`sent`, no `open_rate`. The old reader tested
      // Array.isArray() on the envelope (so the tab painted "No campaigns yet" for every tenant) and its
      // Type/Sent/Open-Rate cells were fed by those missing keys, rendering the literals 'email', 0 and
      // '—' on every row. Reader and columns are the tenant shell's own (www-app loadCampaignsTab); its
      // per-row Activate/Pause/Details buttons are NOT grafted — their cm* module is tenant-only.
      const campaigns = famList(await API.get('/campaigns'), 'campaigns');
      const rows = campaigns.slice(0, 50).map(function (c) {
        return [
          fh(c.name),
          '<span class="badge ' + (c.status === 'active' ? 'badge-success' : 'badge-muted') + '">' + fh(c.status) + '</span>',
          (c.enrol_on_deal_won
            ? '<span class="badge badge-success">Asks on won deals</span>'
            : '<span class="badge badge-muted">—</span>'),
          fh(c.description),
          c.created_at ? new Date(c.created_at).toLocaleDateString() : '—',
        ];
      });
      campaignsTableEl.innerHTML = dataTable(
        ['Name','Status','Trigger','Description','Created'], rows,
        'No campaigns yet. Launch your first marketing campaign.'
      );
    } catch(e) {
      campaignsTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Campaigns endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
