/* CoreSwift ADMIN console module: lists
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

function showAddListModal(){ showModal('New List', '<div class="form-group"><label>List Name</label><input type="text" id="newListName"></div><div class="form-group"><label>Description</label><textarea id="newListDesc" rows="3"></textarea></div><div class="form-group"><label>Type</label><select id="newListType"><option value="static">Static</option><option value="dynamic">Dynamic</option></select></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newListCreate" onclick="createList()">Create</button>'); }
// Wired to the real backend (POST /api/lists -> src/lists/handlers.rs::create). This control used
// to close the modal and toast "List created" with NO request, so the operator was told a list
// existed while `lists` held nothing. Body: {name (required), description, list_type}; list_type
// must be 'static'|'dynamic' (lists_list_type_check) and defaults to 'static'. The tab refreshes
// from TAB_LOADERS['lists'] -> GET /api/lists.
async function createList(){
  const name=((document.getElementById('newListName')||{}).value||'').trim();
  const description=((document.getElementById('newListDesc')||{}).value||'').trim();
  const list_type=((document.getElementById('newListType')||{}).value||'static');
  if(!name){ toast('List name is required','error'); return; }
  const btn=document.getElementById('newListCreate');
  if(btn){ btn.disabled=true; btn.textContent='Creating...'; }
  try {
    await API.post('/lists', { name: name, description: description || null, list_type: list_type });
    closeModal();
    toast('List created','success');
    if (TAB_LOADERS['lists']) TAB_LOADERS['lists']();
  } catch(e){
    toast('Could not create list: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Create'; }
  }
}
TAB_RENDERERS['lists'] = () => {
    return pageHeader('Lists', 'Contact lists for segmentation',
      '<button class="btn btn-primary btn-sm" onclick="showAddListModal()">+ New List</button>') +
    '<div id="listsTable"><div class="loading-wrap"><div class="spinner"></div> Loading lists...</div></div>';
  };

TAB_LOADERS['lists'] = async () => {
    const listsTableEl = document.getElementById('listsTable');
    if (!listsTableEl) return;
    try {
      // GET /api/lists answers {lists:[…]} and a list row carries name/member_count/list_type/
      // created_at ONLY — no `contact_count`, no `count`, no `type`. The old reader tested
      // Array.isArray() on the envelope (so the tab painted "No lists yet" for every tenant) and its
      // Contacts/Type cells read those missing keys, showing "0" and "static" on every row. Reader and
      // columns are the tenant shell's own (www-app loadListsTab); its per-row Members/Evaluate buttons
      // are NOT grafted — their ls* module is tenant-only.
      const lists = famList(await API.get('/lists'), 'lists');
      const rows = lists.slice(0, 50).map(function (l) {
        const dyn = l.list_type === 'dynamic';
        return [
          fh(l.name),
          l.member_count !== null && l.member_count !== undefined ? l.member_count : '—',
          '<span class="badge ' + (dyn ? 'badge-primary' : 'badge-muted') + '">' + fh(l.list_type) + '</span>',
          l.created_at ? new Date(l.created_at).toLocaleDateString() : '—',
        ];
      });
      listsTableEl.innerHTML = dataTable(
        ['Name','Members','Type','Created'], rows,
        'No lists yet. Create a list to segment your contacts.'
      );
    } catch(e) {
      listsTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Lists endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
