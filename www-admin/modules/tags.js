/* CoreSwift ADMIN console module: tags
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddTagModal(){ showModal('New Tag', '<div class="form-group"><label>Tag Name</label><input type="text" id="newTagName"></div><div class="form-group"><label>Color</label><input type="color" id="newTagColor" value="#6366f1"></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newTagCreate" onclick="createTag()">Create</button>'); }
// Wired to the real backend (POST /api/tags — src/tags create_tag). This control used to close the
// modal and toast "Tag created" without issuing ANY request, so the operator was told a tag existed
// while the store held nothing (same false-success class as the Round Robin stub fixed in t_...).
// Body: {name (required), color}. The tab refreshes from TAB_LOADERS['tags'] -> GET /api/tags.
async function createTag(){
  const name=((document.getElementById('newTagName')||{}).value||'').trim();
  const color=((document.getElementById('newTagColor')||{}).value||'#6366f1');
  if(!name){ toast('Tag name is required','error'); return; }
  const btn=document.getElementById('newTagCreate');
  if(btn){ btn.disabled=true; btn.textContent='Creating...'; }
  try {
    await API.post('/tags', { name: name, color: color });
    closeModal();
    toast('Tag created','success');
    if (TAB_LOADERS['tags']) TAB_LOADERS['tags']();
  } catch(e){
    toast('Could not create tag: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Create'; }
  }
}
TAB_RENDERERS['tags'] = () => {
    return pageHeader('Tags', 'Organize contacts with tags',
      '<button class="btn btn-primary btn-sm" onclick="showAddTagModal()">+ New Tag</button>') +
    '<div id="tagsTable"><div class="loading-wrap"><div class="spinner"></div> Loading tags...</div></div>';
  };

TAB_LOADERS['tags'] = async () => {
    const tagsTableEl = document.getElementById('tagsTable');
    if (!tagsTableEl) return;
    try {
      const tags = await API.get('/tags');
      let html = '<div style="display:flex;gap:8px;flex-wrap:wrap">';
      if (Array.isArray(tags) && tags.length > 0) {
        tags.forEach(t => {
          html += `<span class="badge" style="background:${t.color||'var(--accent-subtle)'};color:${t.color?'#fff':'var(--accent-hover)'};padding:6px 14px;font-size:.85rem;cursor:pointer">${escapeHtml(t.name||t.label)}</span>`;
        });
      } else {
        html = '<div class="card" style="width:100%"><div class="card-body"><div class="empty-state"><div class="empty-icon">🏷️</div><h3>No tags yet</h3><p>Create tags to organize your contacts.</p></div></div></div>';
      }
      html += '</div>';
      tagsTableEl.innerHTML = html;
    } catch(e) {
      tagsTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Tags endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
