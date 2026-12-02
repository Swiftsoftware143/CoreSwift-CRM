/* CoreSwift ADMIN console module: email-templates
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// Email Templates carried the same inert Edit button. PUT /api/email-templates/{id} has existed all
// along (name/subject/body/html_body; an absent field is left untouched), so this opens the template
// as it is stored NOW (a fresh read, never a stale list row) and saves the fields an operator edits.
async function editEmailTemplate(btn) {
  const id = (btn && btn.dataset && btn.dataset.id) || '';
  if (!id) { toast('That template has no id, so it cannot be opened.', 'error'); return; }
  let t;
  try {
    const r = await API.get('/email-templates/' + encodeURIComponent(id));
    t = (r && r.item) || r;
  } catch (e) {
    toast('The template could not be read: ' + ((e && e.message) || e), 'error');
    return;
  }
  if (!t) { toast('The template could not be read.', 'error'); return; }
  showModal('Edit email template',
    '<div class="form-group"><label>Name</label><input type="text" id="et-name" value="' + escapeHtmlAttr(t.name || '') + '"></div>' +
    '<div class="form-group"><label>Subject</label><input type="text" id="et-subject" value="' + escapeHtmlAttr(t.subject || '') + '"></div>' +
    '<div class="form-group"><label>Body</label><textarea id="et-body" rows="14" style="font-family:ui-monospace,monospace;width:100%">' + escapeHtml(t.body || '') + '</textarea></div>' +
    (t.html_body ? '<p class="form-hint">This template also carries an HTML body (' + escapeHtml(String(t.html_body).length) + ' characters). Saving the text above leaves it untouched.</p>' : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="saveEmailTemplate(this)" data-id="' + escapeHtmlAttr(id) + '">Save</button>', true);
}

async function saveEmailTemplate(btn) {
  const id = (btn && btn.dataset && btn.dataset.id) || '';
  const name = ((document.getElementById('et-name') || {}).value || '');
  const subject = ((document.getElementById('et-subject') || {}).value || '');
  const body = ((document.getElementById('et-body') || {}).value || '');
  if (!String(subject).trim()) { toast('A template needs a subject.', 'error'); return; }
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Saving…';
  try {
    await API.put('/email-templates/' + encodeURIComponent(id), { name: name, subject: subject, body: body });
    toast('Template saved.', 'success');
    closeModal();
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['email-templates']) TAB_LOADERS['email-templates']();
  } catch (e) {
    toast('The template could not be saved: ' + ((e && e.message) || e), 'error');
    btn.disabled = false;
    btn.textContent = label;
  }
}

// Auth
// A sign-in must never post twice: Enter is now wired on both fields as well as the
// button, and a held key would otherwise fire a request per repeat.
let loginBusy = false;
function showAddTemplateModal(){ if(!isPlatformUser()){ toast('Email templates are managed by the platform administrator.','error'); return; } showModal('New Template', '<div class="form-group"><label>Template Name</label><input type="text" id="newTemplateName"></div><div class="form-group"><label>Subject</label><input type="text" id="newTemplateSubject"></div><div class="form-group"><label>Body</label><textarea rows="6" id="newTemplateBody"></textarea></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newTemplateCreate" onclick="createTemplate()">Save</button>'); }
// Wired to POST /api/email-templates (src/email_templates.rs::create). This control used to close
// the modal and toast "Template saved" issuing NO request, so the operator was told a template
// existed while email_templates held nothing. name/subject/template_type are NOT NULL in the live
// table; template_type 'email' is what email.rs resolves. The tab refreshes from
// TAB_LOADERS['email-templates'] -> GET /api/email-templates.
async function createTemplate(){
  const name=((document.getElementById('newTemplateName')||{}).value||'').trim();
  const subject=((document.getElementById('newTemplateSubject')||{}).value||'').trim();
  const body=((document.getElementById('newTemplateBody')||{}).value||'');
  if(!name){ toast('Template name is required','error'); return; }
  if(!subject){ toast('Subject is required','error'); return; }
  const btn=document.getElementById('newTemplateCreate');
  if(btn){ btn.disabled=true; btn.textContent='Saving...'; }
  try {
    await API.post('/email-templates', { name: name, subject: subject, body: body, template_type: 'email' });
    closeModal();
    toast('Template saved','success');
    if (TAB_LOADERS['email-templates']) TAB_LOADERS['email-templates']();
  } catch(e){
    toast('Could not save template: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Save'; }
  }
}
TAB_RENDERERS['email-templates'] = () => {
    return pageHeader('Email Templates', 'Reusable email templates',
      '<button class="btn btn-primary btn-sm" onclick="showAddTemplateModal()">+ New Template</button>') +
    '<div id="templatesTable"><div class="loading-wrap"><div class="spinner"></div> Loading templates...</div></div>';
  };

TAB_LOADERS['email-templates'] = async () => {
    const templatesTableEl = document.getElementById('templatesTable');
    if (!templatesTableEl) return;
    try {
      // GET /api/templates was never registered on this binary (404), so this panel could only
      // ever render its own error text. The template store is /api/email-templates
      // (src/email_templates.rs, mounted in main.rs) and answers {count, items}. Same fix the
      // tenant shell already carries for its own Email Templates tab.
      const tRes = await API.get('/email-templates');
      const templates = Array.isArray(tRes) ? tRes : (tRes.items || tRes.templates || []);
      let rows = [];
      if (Array.isArray(templates)) {
        rows = templates.slice(0, 50).map(t => [
          escapeHtml(t.name || '—'),
          escapeHtml(t.subject || '—'),
          `<span class="badge badge-muted">${escapeHtml(t.template_type || t.type || 'email')}</span>`,
          escapeHtml(t.updated_at ? new Date(t.updated_at).toLocaleDateString() : '—'),
          `<button class="btn btn-ghost btn-xs" data-ops="template-edit" data-id="${escapeHtmlAttr(t.id || '')}" onclick="editEmailTemplate(this)">Edit</button>`
        ]);
      }
      templatesTableEl.innerHTML = dataTable(
        ['Name','Subject','Type','Updated',''], rows,
        'No templates yet. Create reusable email templates.'
      );
    } catch(e) {
      templatesTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Templates endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
