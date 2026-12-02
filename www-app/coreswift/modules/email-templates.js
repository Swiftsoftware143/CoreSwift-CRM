/* CoreSwift console module: email-templates
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// Email Templates tab — create + edit both go to /api/comms/templates (message_templates).
// The modal used to be a stub: it toasted "Template saved" and issued no request at all.
let TPL_CACHE = [];

function templateModal(heading, preset, save) {
  showModal(heading,
    '<div class="form-group"><label>Name</label><input type="text" id="tplName" value="' + escapeHtmlAttr(preset.name || '') + '"></div>' +
    '<div class="form-group"><label>Channel</label><select id="tplChannel">' +
      ['email','sms','whatsapp'].map(c => '<option value="' + c + '"' + ((preset.channel || 'email') === c ? ' selected' : '') + '>' + c + '</option>').join('') +
    '</select></div>' +
    '<div class="form-group"><label>Subject</label><input type="text" id="tplSubject" value="' + escapeHtmlAttr(preset.subject || '') + '"></div>' +
    '<div class="form-group"><label>Body</label><textarea rows="6" id="tplBody">' + escapeHtml(preset.body || '') + '</textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="tplSave">Save</button>');
  const b = document.getElementById('tplSave');
  if (b) b.addEventListener('click', async () => {
    b.disabled = true;
    try { await save(b); }
    catch (e) { toast('Could not save: ' + e.message, 'error'); b.disabled = false; }
  });
}

function showAddTemplateModal() {
  templateModal('New Template', {}, async (b) => {
    const name = document.getElementById('tplName').value.trim();
    const body = document.getElementById('tplBody').value.trim();
    if (!name || !body) { toast('Name and body are required', 'error'); b.disabled = false; return; }
    await API.post('/comms/templates', {
      name: name,
      channel: document.getElementById('tplChannel').value,
      subject: document.getElementById('tplSubject').value.trim() || null,
      body: body
    });
    closeModal(); toast('Template created', 'success');
    const el = document.getElementById('templatesTable'); if (el) await TAB_LOADERS['email-templates']();
  });
}

function editTemplate(id) {
  const t = (TPL_CACHE || []).find(x => String(x.id) === String(id));
  if (!t) { toast('Template not found — reloading', 'error'); return; }
  templateModal('Edit Template', t, async (b) => {
    const body = document.getElementById('tplBody').value.trim();
    if (!body) { toast('Body is required', 'error'); b.disabled = false; return; }
    // PATCH takes subject/body/variables only — name and channel are fixed at creation.
    await API.patch('/comms/templates/' + encodeURIComponent(t.id), {
      subject: document.getElementById('tplSubject').value.trim() || null,
      body: body
    });
    closeModal(); toast('Template updated', 'success');
    await TAB_LOADERS['email-templates']();
  });
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['email-templates'] = () => {
    return pageHeader('Email Templates', 'Reusable email templates',
      '<button class="btn btn-primary btn-sm" onclick="showAddTemplateModal()">+ New Template</button>') +
    '<div id="templatesTable"><div class="loading-wrap"><div class="spinner"></div> Loading templates...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['email-templates'] = async () => {
    // GET /api/templates was never registered on this binary (404), so this tab could only ever
    // render its own error text. The tenant-facing template store is /api/comms/templates
    // (message_templates: channel email | sms | whatsapp). It belongs to the comms module, so a
    // plan without that module answers 402 and API.call raises the upgrade banner — the same
    // contract every other consumer of that module sees.
    const el = document.getElementById('templatesTable');
    if (!el) return;
    try {
      const d = await API.get('/comms/templates?per_page=50');
      TPL_CACHE = (d && d.templates) || [];
      const rows = TPL_CACHE.slice(0, 50).map(t => [
        escapeHtml(t.name || '—'),
        escapeHtml(t.subject || '—'),
        `<span class="badge badge-muted">${escapeHtml(t.channel || 'email')}</span>`,
        escapeHtml(t.updated_at ? new Date(t.updated_at).toLocaleDateString() : '—'),
        `<button class="btn btn-ghost btn-xs" onclick="editTemplate('${escapeHtml(String(t.id || ''))}')">Edit</button>`
      ]);
      el.innerHTML = dataTable(
        ['Name','Subject','Channel','Updated',''], rows,
        'No templates yet. Create reusable email templates.'
      );
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Templates: ${escapeHtml(e.message)}</p></div></div>`;
    }
  };
