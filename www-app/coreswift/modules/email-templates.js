/* CoreSwift console module: email-templates
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// Email Templates tab — create + edit both go to /api/comms/templates (message_templates).
// The modal used to be a stub: it toasted "Template saved" and issued no request at all.
let TPL_CACHE = [];
let TPL_LINK_CATS = [];
let TPL_LINK_RULES = [];
let TPL_CATEGORY = 'custom';
let TPL_TAGS = [];
let TPL_SELECTED_TAGS = [];

// The editor's link box (kanban t_30de16b1; type-ahead tag field kanban t_8a0575be): pick a link
// TYPE, destination, tag(s) and optional automation, and the link is created and dropped into the
// body. Every link in a sent message is rewritten per recipient into a signed redirect at send time.
async function tplLoadLinkChoices() {
  const catSel = document.getElementById('tplLinkCat');
  const autoSel = document.getElementById('tplLinkAuto');
  try {
    const d = await API.get('/tracked-links/catalog');
    TPL_LINK_CATS = (d && Array.isArray(d.categories)) ? d.categories : [];
  } catch (e) { TPL_LINK_CATS = []; }
  if (catSel) {
    catSel.innerHTML = (TPL_LINK_CATS.length ? TPL_LINK_CATS : [{ slug: 'custom', label: 'Custom' }])
      .map(c => '<option value="' + escapeHtmlAttr(c.slug) + '">' + escapeHtml(c.label) +
        (c.click_tag_name ? ' — ' + escapeHtml(c.click_tag_name) : '') + '</option>').join('');
  }
  try {
    const r = await API.get('/automation/rules');
    TPL_LINK_RULES = (r && Array.isArray(r.rules)) ? r.rules : [];
  } catch (e) { TPL_LINK_RULES = []; }
  if (autoSel) {
    autoSel.innerHTML = '<option value="">No automation</option>' + TPL_LINK_RULES.map(x =>
      '<option value="' + escapeHtmlAttr(String(x.id)) + '">' + escapeHtml(String(x.name || 'Automation')) + '</option>').join('');
  }
  TPL_SELECTED_TAGS = [];
  try {
    TPL_TAGS = famList(await API.get('/tags'), 'tags').filter(t => t.is_active !== false);
  } catch (e) { TPL_TAGS = []; }
  tplRenderTagChips();
  tplTagSearchInput();
  TPL_CATEGORY = (catSel && catSel.value) || (TPL_LINK_CATS[0] && TPL_LINK_CATS[0].slug) || 'custom';
  tplSetCategory(TPL_CATEGORY);
}

// §4: the same dedupe key the server uses, so the type-ahead offers an existing tag instead of
// ever proposing a second near-duplicate spelling.
function tplKeyOf(s) {
  return String(s == null ? '' : s).toLowerCase().trim().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
}

function tplTopicTagName(topic) {
  const t = tplKeyOf(topic);
  return t ? ('interest-' + t) : '';
}

function tplSetCategory(slug) {
  TPL_CATEGORY = slug;
  const topicRow = document.getElementById('tplTopicRow');
  if (topicRow) topicRow.style.display = (slug === 'preference') ? '' : 'none';
  const cat = TPL_LINK_CATS.filter(c => c.slug === slug)[0] || {};
  if (cat.click_tag_name && slug !== 'preference' && slug !== 'custom') {
    const key = tplKeyOf(cat.click_tag_name);
    const existing = TPL_TAGS.filter(t => tplKeyOf(t.name) === key)[0];
    if (existing) {
      if (TPL_SELECTED_TAGS.indexOf(String(existing.id)) < 0) TPL_SELECTED_TAGS.push(String(existing.id));
      tplRenderTagChips();
    } else {
      API.post('/tags', { name: cat.click_tag_name }).then(t => {
        if (!t || !t.id) return;
        TPL_TAGS.push(t);
        if (TPL_SELECTED_TAGS.indexOf(String(t.id)) < 0) TPL_SELECTED_TAGS.push(String(t.id));
        tplRenderTagChips();
      }).catch(() => {});
    }
  }
}

function tplTagChip(t) {
  return '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff;display:inline-flex;align-items:center;gap:5px">' +
    escapeHtml(String(t.name)) +
    '<button type="button" onclick="tplTagToggle(\'' + escapeHtmlAttr(String(t.id)) + '\')" ' +
      'style="background:none;border:none;color:#fff;cursor:pointer;font-size:13px;line-height:1;padding:0" ' +
      'title="Untick this tag">×</button></span>';
}

function tplRenderTagChips() {
  const box = document.getElementById('tplTagChips');
  if (!box) return;
  const chosen = TPL_TAGS.filter(t => TPL_SELECTED_TAGS.indexOf(String(t.id)) >= 0);
  box.innerHTML = chosen.length ? chosen.map(tplTagChip).join(' ')
    : '<span style="color:var(--text-muted);font-size:13px">No tags ticked yet.</span>';
}

function tplTagToggle(id) {
  const sid = String(id);
  const i = TPL_SELECTED_TAGS.indexOf(sid);
  if (i >= 0) TPL_SELECTED_TAGS.splice(i, 1); else TPL_SELECTED_TAGS.push(sid);
  tplRenderTagChips();
  tplTagSearchInput();
}

function tplTagSearchInput() {
  const input = document.getElementById('tplTagSearch');
  const results = document.getElementById('tplTagResults');
  if (!input || !results) return;
  const q = input.value.trim();
  const qKey = tplKeyOf(q);
  const matches = q
    ? TPL_TAGS.filter(t => String(t.name).toLowerCase().indexOf(q.toLowerCase()) >= 0)
    : TPL_TAGS.slice();
  const exact = q ? TPL_TAGS.filter(t => tplKeyOf(t.name) === qKey)[0] : null;
  let html = matches.slice(0, 30).map(t => {
    const on = TPL_SELECTED_TAGS.indexOf(String(t.id)) >= 0;
    return '<div style="display:flex;align-items:center;gap:8px;padding:5px 8px;cursor:pointer" ' +
      'onclick="tplTagToggle(\'' + escapeHtmlAttr(String(t.id)) + '\')">' +
      '<input type="checkbox" tabindex="-1" style="pointer-events:none"' + (on ? ' checked' : '') + '>' +
      '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff">' + escapeHtml(String(t.name)) + '</span>' +
      '</div>';
  }).join('');
  if (q && !exact) {
    html += '<div style="padding:5px 8px;cursor:pointer;color:var(--accent)" onclick="tplTagCreateFromSearch()">' +
      '＋ Create “' + escapeHtml(q) + '”</div>';
  }
  if (!html) html = '<div style="padding:5px 8px;color:var(--text-muted);font-size:13px">No tags yet — type a name to create one.</div>';
  results.innerHTML = html;
  results.style.display = 'block';
}

function tplTagResultsHide() {
  setTimeout(() => { const r = document.getElementById('tplTagResults'); if (r) r.style.display = 'none'; }, 150);
}

async function tplTagCreateFromSearch() {
  const input = document.getElementById('tplTagSearch');
  const name = ((input || {}).value || '').trim();
  if (!name) return;
  try {
    const t = await API.post('/tags', { name: name });
    if (!t || !t.id) return;
    TPL_TAGS.push(t);
    TPL_SELECTED_TAGS.push(String(t.id));
    if (input) input.value = '';
    tplRenderTagChips();
    tplTagSearchInput();
    tplShowAutomationShortcut(t);
    toast('Tag created and ticked', 'success');
  } catch (e) {
    toast('Could not create the tag: ' + e.message, 'error');
  }
}

// A brand-new tag starts with no automation. This one-line shortcut opens the New Rule modal
// already set to "Tag added" / this tag.
function tplShowAutomationShortcut(tag) {
  const box = document.getElementById('tplTagAutoShortcut');
  if (!box || !tag || !tag.id) return;
  box.innerHTML = '<button type="button" class="btn btn-ghost btn-xs" onclick="openNewRuleWithPreset({trigger_type:\'TagAdded\',trigger_config:{tag_id:\'' +
    escapeHtmlAttr(String(tag.id)) + '\'}})">Use “' + escapeHtml(String(tag.name)) + '” to start an automation</button>';
}

async function tplInsertTrackedLink() {
  const url = (((document.getElementById('tplLinkUrl') || {}).value) || '').trim();
  const label = (((document.getElementById('tplLinkLabel') || {}).value) || '').trim();
  const category = (((document.getElementById('tplLinkCat') || {}).value) || 'custom').trim();
  const automation = (((document.getElementById('tplLinkAuto') || {}).value) || '').trim();
  if (!url) { toast('Type the destination URL first', 'error'); return; }
  const body = {
    target_url: url,
    label: label,
    category: category,
    automation_rule_id: automation || 'none'
  };
  if (TPL_SELECTED_TAGS.length) body.tag_ids = TPL_SELECTED_TAGS.slice();
  if (category === 'preference') {
    const topic = (((document.getElementById('tplTopic') || {}).value) || '').trim();
    const name = tplTopicTagName(topic);
    if (name) body.tag_names = [name];
  }
  try {
    await API.post('/tracked-links', body);
    const ta = document.getElementById('tplBody');
    if (ta) {
      const start = (typeof ta.selectionStart === 'number') ? ta.selectionStart : ta.value.length;
      const end = (typeof ta.selectionEnd === 'number') ? ta.selectionEnd : ta.value.length;
      const text = (label ? label + ': ' : '') + url;
      ta.value = ta.value.slice(0, start) + text + ta.value.slice(end);
      const caret = start + text.length;
      ta.focus();
      try { ta.setSelectionRange(caret, caret); } catch (_) {}
    }
    const u = document.getElementById('tplLinkUrl'); if (u) u.value = '';
    const l = document.getElementById('tplLinkLabel'); if (l) l.value = '';
    const topicEl = document.getElementById('tplTopic'); if (topicEl) topicEl.value = '';
    TPL_SELECTED_TAGS = [];
    tplRenderTagChips();
    const shortcut = document.getElementById('tplTagAutoShortcut'); if (shortcut) shortcut.innerHTML = '';
    toast('Tracked link created and inserted', 'success');
  } catch (e) {
    toast('Could not create the tracked link: ' + e.message, 'error');
  }
}

function templateModal(heading, preset, save) {
  showModal(heading,
    '<div class="form-group"><label>Name</label><input type="text" id="tplName" value="' + escapeHtmlAttr(preset.name || '') + '"></div>' +
    '<div class="form-group"><label>Channel</label><select id="tplChannel">' +
      ['email','sms','whatsapp'].map(c => '<option value="' + c + '"' + ((preset.channel || 'email') === c ? ' selected' : '') + '>' + c + '</option>').join('') +
    '</select></div>' +
    '<div class="form-group"><label>Subject</label><input type="text" id="tplSubject" value="' + escapeHtmlAttr(preset.subject || '') + '"></div>' +
    '<div class="form-group"><label>Body</label><textarea rows="6" id="tplBody">' + escapeHtml(preset.body || '') + '</textarea></div>' +
    // The link box: link type / tag field / automation (kanban t_30de16b1, type-ahead tags t_8a0575be).
    '<div class="form-group"><label>Add a tracked link (optional)</label>' +
    '<div style="display:grid;gap:6px">' +
    '<div style="display:flex;gap:6px"><select id="tplLinkCat" style="flex:1" onchange="tplSetCategory(this.value)"></select>' +
    '<input type="text" id="tplLinkLabel" placeholder="Label (optional)" style="flex:1"></div>' +
    '<div id="tplTopicRow" style="display:none"><input type="text" id="tplTopic" placeholder="Topic, e.g. product updates">' +
    '<div class="form-hint">Tags the contact <code>interest-&lt;topic&gt;</code> on a real click — no need to type the prefix.</div></div>' +
    '<div><div id="tplTagChips" style="margin-bottom:4px"></div>' +
    '<div style="position:relative">' +
    '<input type="text" id="tplTagSearch" placeholder="Type to find or create a tag" autocomplete="off" ' +
      'oninput="tplTagSearchInput()" onfocus="tplTagSearchInput()" onblur="tplTagResultsHide()">' +
    '<div id="tplTagResults" style="display:none;position:absolute;left:0;right:0;z-index:20;' +
      'background:var(--bg-card,#fff);border:1px solid var(--border);border-radius:6px;' +
      'margin-top:2px;max-height:170px;overflow:auto;box-shadow:0 4px 10px rgba(0,0,0,.12)"></div></div>' +
    '<div id="tplTagAutoShortcut" style="margin-top:4px"></div></div>' +
    '<div style="display:flex;gap:6px"><input type="url" id="tplLinkUrl" placeholder="https://destination" style="flex:2">' +
    '<select id="tplLinkAuto" style="flex:1"></select>' +
    '<button type="button" class="btn btn-secondary btn-sm" onclick="tplInsertTrackedLink()">Create &amp; insert</button></div>' +
    '<div class="form-hint">The link type pre-fills its default click tag, or tick/create your own above; each recipient is ' +
    'tracked through their own redirect. Clicks are tagged in the background and bot/scanner clicks are ignored. Unsubscribe ' +
    'links are never tracked.</div></div></div>' +
    // Merge fields come from the SERVER (GET /api/email-templates/merge-fields) — the same list the
    // automation lane fills at send time. This route had no screen at all, so an operator writing a
    // template had to guess the token names, and a guessed name is mailed as literal braces.
    '<div class="form-group"><label>Merge fields</label>' +
    '<div id="tplMergeFields" style="display:flex;flex-wrap:wrap;gap:6px;min-height:26px">' +
    '<span style="font-size:12px;color:var(--text-secondary)">Loading fields…</span></div>' +
    '<div style="font-size:12px;color:var(--text-secondary);margin-top:6px">' +
    'Click a field to place it at the cursor in the body. These are filled from the contact the ' +
    'automation fires for (and your workspace brand); anything else is sent as plain text.</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="tplSave">Save</button>');
  tplLoadMergeFields();
  tplLoadLinkChoices();
  const b = document.getElementById('tplSave');
  if (b) b.addEventListener('click', async () => {
    b.disabled = true;
    try { await save(b); }
    catch (e) { toast('Could not save: ' + e.message, 'error'); b.disabled = false; }
  });
}

// The merge-field list, straight from the server's own registry. A failed read says so plainly —
// it never paints a guessed field name, because a guessed token is mailed as literal braces.
async function tplLoadMergeFields() {
  const box = document.getElementById('tplMergeFields');
  if (!box) return;
  try {
    const d = await API.get('/email-templates/merge-fields');
    const fields = (d && Array.isArray(d.fields)) ? d.fields : [];
    if (!fields.length) {
      box.innerHTML = '<span style="font-size:12px;color:var(--text-secondary)">No merge fields are available for this template type.</span>';
      return;
    }
    box.innerHTML = fields.map(function (f) {
      return '<button type="button" class="btn btn-ghost btn-xs" data-merge-field="' + escapeHtmlAttr(f) +
        '" onclick="tplInsertField(this.getAttribute(\'data-merge-field\'))">{{' + escapeHtml(f) + '}}</button>';
    }).join('');
  } catch (e) {
    box.innerHTML = '<span style="font-size:12px;color:var(--text-secondary)">Merge fields could not be loaded: ' +
      escapeHtml(e && e.message ? e.message : String(e)) + '</span>';
  }
}

// Place {{field}} at the cursor in the body (the subject when the body is not on screen).
function tplInsertField(field) {
  if (!field) return;
  const token = '{{' + field + '}}';
  const ta = document.getElementById('tplBody') || document.getElementById('tplSubject');
  if (!ta) return;
  const start = (typeof ta.selectionStart === 'number') ? ta.selectionStart : ta.value.length;
  const end = (typeof ta.selectionEnd === 'number') ? ta.selectionEnd : ta.value.length;
  ta.value = ta.value.slice(0, start) + token + ta.value.slice(end);
  const caret = start + token.length;
  ta.focus();
  try { ta.setSelectionRange(caret, caret); } catch (_) {}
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
