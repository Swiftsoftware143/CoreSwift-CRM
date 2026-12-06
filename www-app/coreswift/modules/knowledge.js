/* CoreSwift console module: knowledge
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ── CS-22: the customer-facing ticket thread (GET /tickets/:id + POST /tickets/:id/messages) ──
// ── Knowledge Base (David, 2026-11-14) ───────────────────────────────────────────────────────────
// Articles are written once and read by two audiences: customers (through the widget's search) and the
// team. The visibility switch is on every article and it is the server that enforces it — this page only
// shows what the API returned, so there is no client-side filter to get the rule wrong.
const KB = { articles: [], sections: [] };

// Sections are the menu a customer sees, and the link below is the page they land on.
function renderKbSections() {
  const el = document.getElementById('kbSections');
  if (!el) return;
  const ws = (STATE.user && (STATE.user.workspace_slug || STATE.user.workspace)) || '';
  const rows = KB.sections.map(x =>
    '<div style="display:flex;gap:8px;align-items:baseline;padding:4px 0;border-bottom:1px solid var(--border)">' +
      '<span style="flex:1">' + escapeHtml(x.name) + '</span>' +
      '<span style="font-size:12px;color:var(--text-muted)">' +
        KB.articles.filter(a => a.category_id === x.id).length + ' article(s)</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="kbDeleteSection(\'' + escapeHtml(String(x.id)) + '\')">Delete</button>' +
    '</div>').join('');
  el.innerHTML = (KB.sections.length ? rows : '<p style="color:var(--text-secondary)">No sections yet.</p>') +
    '<div style="display:flex;gap:6px;margin-top:8px;flex-wrap:wrap">' +
      '<input id="kbNewSection" placeholder="New section name" style="flex:1;min-width:150px;padding:7px 10px;border:1px solid var(--border);border-radius:8px;font:inherit">' +
      '<button class="btn btn-secondary btn-xs" onclick="kbAddSection()">Add section</button>' +
      '<a class="btn btn-secondary btn-xs" target="_blank" rel="noopener" href="/help/' + encodeURIComponent(ws) + '">Open the help centre ↗</a>' +
    '</div>';
}

// ── Learning from what was already answered (David, 2026-11-14) ─────────────────────────────────
// A solved ticket is drafted into a DRAFT article by the background pass. Nothing is published here: the panel
// lists what is waiting, with the ticket it came from, and the two decisions a person can make — review it, or
// throw it away. The counts are the loop's own record of whether it is paying off.
async function loadLearning() {
  const el = document.getElementById('learnPanel');
  if (!el) return;
  try {
    const d = await API.get('/helpdesk/kb/learning');
    const rows = (d && d.candidates) || [];
    const head = '<p style="margin:0 0 8px;color:var(--text-secondary)">' +
      (d.waiting || 0) + ' waiting · ' + (d.published || 0) + ' published from tickets · ' +
      (d.discarded || 0) + ' discarded</p>';
    if (!rows.length) {
      el.innerHTML = head + '<p style="color:var(--text-muted)">Nothing waiting. Solve a ticket and reply to it, ' +
        'and the answer appears here as a draft for you to review.</p>';
      return;
    }
    el.innerHTML = head + rows.map(c =>
      '<div style="border:1px solid var(--border);border-radius:10px;padding:10px;margin-bottom:8px">' +
        '<div style="display:flex;gap:8px;align-items:baseline;flex-wrap:wrap">' +
          (c.ticket_number ? '<code>#' + escapeHtml(String(c.ticket_number)) + '</code>' : '') +
          '<strong style="flex:1">' + escapeHtml(c.article_title || c.ticket_subject || '') + '</strong>' +
          '<span class="badge badge-warning">' + escapeHtml(c.status) + '</span>' +
        '</div>' +
        '<div style="font-size:12px;color:var(--text-muted)">from “' + escapeHtml(c.ticket_subject || '') + '”</div>' +
        '<div style="margin-top:8px;display:flex;gap:6px;flex-wrap:wrap">' +
          (c.article_id
            ? '<button class="btn btn-primary btn-xs" onclick="kbEdit(\'' + escapeHtml(String(c.article_id)) + '\')">Review and publish</button>'
            : '<span style="font-size:12px;color:var(--text-muted)">drafting…</span>') +
          '<button class="btn btn-ghost btn-xs" onclick="learnDiscard(\'' + escapeHtml(String(c.id)) + '\')">Discard</button>' +
        '</div>' +
      '</div>').join('');
  } catch (e) {
    el.innerHTML = '<p style="color:var(--text-secondary)">' + escapeHtml(e.message) + '</p>';
  }
}

async function learnDiscard(id) {
  if (!confirmThen('Throw this suggestion away? The draft is deleted; the ticket is unaffected.')) return;
  try {
    await API.post('/helpdesk/kb/learning/' + id + '/discard', {});
    toast('Discarded', 'success');
    loadLearning();
    loadKb();
  } catch (e) { toast(e.message, 'error'); }
}

// Drafting from a description: the model writes, a person decides. Everything lands as a draft, and the
// button says so before anything is generated.
async function kbGenerate() {
  const btn = document.getElementById('genGo');
  const out = document.getElementById('genOut');
  const about = (document.getElementById('genAbout') || {}).value || '';
  if (!about.trim()) { toast('Describe the business first', 'error'); return; }
  btn.disabled = true;
  const label = btn.textContent;
  btn.textContent = 'Drafting…';
  out.innerHTML = '';
  try {
    const d = await API.post('/helpdesk/kb/generate', {
      about: about,
      industry: (document.getElementById('genIndustry') || {}).value || null,
      audience: (document.getElementById('genAudience') || {}).value || null,
      questions: (document.getElementById('genQuestions') || {}).value || null,
      section: (document.getElementById('genSection') || {}).value || null,
      count: parseInt((document.getElementById('genCount') || {}).value || '6', 10)
    });
    out.innerHTML = '<div class="badge badge-warning">' + (d.drafted || 0) + ' draft(s) ready to review</div>' +
      '<ul style="margin:8px 0 0 18px">' + ((d.articles || []).map(a =>
        '<li>' + escapeHtml(a.title) + ' <span style="color:var(--text-muted)">— draft</span></li>').join('')) + '</ul>' +
      '<p style="color:var(--text-secondary);font-size:12px;margin-top:6px">' + escapeHtml(d.note || '') + '</p>';
    toast('Drafted ' + (d.drafted || 0) + ' article(s)', 'success');
    loadKb();
  } catch (e) {
    out.innerHTML = '<p style="color:#b45309">' + escapeHtml(e.message) + '</p>';
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
}

async function kbAddSection() {
  const el = document.getElementById('kbNewSection');
  const name = ((el && el.value) || '').trim();
  if (!name) { toast('Give the section a name', 'error'); return; }
  try {
    await API.post('/helpdesk/kb/sections', { name: name });
    toast('Section added', 'success');
    loadKb();
  } catch (e) { toast(e.message, 'error'); }
}

async function kbDeleteSection(id) {
  if (!confirmThen('Delete this section? Its articles stay, uncategorised.')) return;
  try { await API.del('/helpdesk/kb/sections/' + id); toast('Deleted', 'success'); loadKb(); }
  catch (e) { toast(e.message, 'error'); }
}

async function loadKb() {
  const el = document.getElementById('kbTable');
  if (!el) return;
  try {
    const d = await API.get('/helpdesk/kb');
    KB.articles = (d && d.articles) || [];
    try {
      const sec = await API.get('/helpdesk/kb/sections');
      KB.sections = (sec && sec.sections) || [];
    } catch (e) { KB.sections = []; }
    renderKbSections();
    const rows = KB.articles.map(a => {
      const badge = a.status === 'published'
        ? '<span class="badge badge-success">published</span>'
        : a.status === 'draft'
          ? '<span class="badge badge-warning">draft</span>'
          : '<span class="badge badge-muted">archived</span>';
      const vis = a.visibility === 'internal'
        ? '<span class="badge badge-muted">team only</span>'
        : '<span class="badge badge-success">customers</span>';
      return [
        escapeHtml(a.title || '—'),
        badge,
        vis,
        escapeHtml((a.body_md || '').slice(0, 70)) + ((a.body_md || '').length > 70 ? '…' : ''),
        escapeHtml(a.updated_at ? new Date(a.updated_at).toLocaleDateString() : '—'),
        '<button class="btn btn-ghost btn-xs" onclick="kbEdit(\'' + escapeHtml(String(a.id)) + '\')">Edit</button>' +
        ' <button class="btn btn-ghost btn-xs" onclick="kbDelete(\'' + escapeHtml(String(a.id)) + '\')">Delete</button>'
      ];
    });
    el.innerHTML = dataTable(['Title', 'Status', 'Who can read it', 'Starts', 'Updated', ''], rows,
      'No articles yet. Write the answer to the question your customers ask most.');
  } catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">' +
      escapeHtml(e.message) + '</p></div></div>';
  }
}

function kbNew() { kbEdit(null); }

function kbEdit(id) {
  const a = id ? KB.articles.find(x => String(x.id) === String(id)) : null;
  const html =
    '<div class="form-group"><label>Title (this becomes the page address)</label>' +
    '<input type="text" id="kbTitle" value="' + escapeHtml(a ? a.title : '') + '"></div>' +
    '<div class="form-group"><label>The answer</label>' +
    '<textarea rows="10" id="kbBody" placeholder="Plain language. What to do, step by step.">' +
    escapeHtml(a ? a.body_md : '') + '</textarea></div>' +
    '<div class="form-group"><label>Section (optional)</label><select id="kbSection">' +
      '<option value="">— no section —</option>' +
      KB.sections.map(x => '<option value="' + escapeHtml(String(x.id)) + '"' +
        (a && a.category_id === x.id ? ' selected' : '') + '>' + escapeHtml(x.name) + '</option>').join('') +
    '</select><div style="font-size:12px;color:var(--text-muted)">Sections are the menu of your help centre.</div></div>' +
    '<div class="form-group"><label>Status</label><select id="kbStatus">' +
      ['draft', 'published', 'archived'].map(v =>
        '<option value="' + v + '"' + ((a ? a.status : 'draft') === v ? ' selected' : '') + '>' + v + '</option>').join('') +
    '</select></div>' +
    '<div class="form-group"><label>Who can read it</label><select id="kbVis">' +
      '<option value="public"' + ((a ? a.visibility : 'public') === 'public' ? ' selected' : '') +
        '>Customers (shown in the widget&rsquo;s search)</option>' +
      '<option value="internal"' + (a && a.visibility === 'internal' ? ' selected' : '') +
        '>Team only (never shown to a customer)</option>' +
    '</select></div>';
  showModal(a ? '📚 Edit article' : '📚 New article', html,
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="kbSave(' + (id ? "'" + id + "'" : 'null') + ')">Save</button>', true);
}

async function kbSave(id) {
  const title = (document.getElementById('kbTitle') || {}).value || '';
  const body = (document.getElementById('kbBody') || {}).value || '';
  const status = (document.getElementById('kbStatus') || {}).value || 'draft';
  const section = (document.getElementById('kbSection') || {}).value || null;
  const visibility = (document.getElementById('kbVis') || {}).value || 'public';
  if (!title.trim()) { toast('An article needs a title', 'error'); return; }
  try {
    if (id) {
      await API.patch('/helpdesk/kb/' + id, { title: title, body_md: body, status: status, visibility: visibility, section: section });
    } else {
      await API.post('/helpdesk/kb', { title: title, body_md: body, status: status, visibility: visibility, section: section });
    }
    closeModal();
    toast(status === 'published' ? 'Published' : 'Saved', 'success');
    loadKb();
  } catch (e) { toast(e.message, 'error'); }
}

async function kbDelete(id) {
  const a = KB.articles.find(x => String(x.id) === String(id));
  if (!confirmThen('Delete "' + ((a && a.title) || 'this article') + '"? This cannot be undone.')) return;
  try {
    await API.del('/helpdesk/kb/' + id);
    toast('Deleted', 'success');
    loadKb();
  } catch (e) { toast(e.message, 'error'); }
}

// ── Saved answers (David, 2026-11-14) ────────────────────────────────────────────────────────────
// The same question fifty times should cost one answer. The placeholders are filled by the SERVER at the
// moment of insertion (POST /helpdesk/canned/:id/render), so what an agent sees in the box is exactly what
// the customer receives; a browser-side substitution could quietly disagree with the server's.
const CR = { replies: [] };

async function loadCanned() {
  const el = document.getElementById('crTable');
  if (!el) return;
  try {
    const d = await API.get('/helpdesk/canned');
    CR.replies = (d && d.replies) || [];
    const rows = CR.replies.map(r => [
      escapeHtml(r.title || '—'),
      r.shortcut ? '<code>/' + escapeHtml(r.shortcut) + '</code>' : '—',
      escapeHtml((r.body_md || '').slice(0, 70)) + ((r.body_md || '').length > 70 ? '…' : ''),
      escapeHtml(String(r.use_count || 0)),
      '<button class="btn btn-ghost btn-xs" onclick="crEdit(\'' + escapeHtml(String(r.id)) + '\')">Edit</button>' +
      ' <button class="btn btn-ghost btn-xs" onclick="crDelete(\'' + escapeHtml(String(r.id)) + '\')">Delete</button>'
    ]);
    el.innerHTML = dataTable(['Title', 'Shortcut', 'Text', 'Used', ''], rows,
      'No saved answers yet. Write the ones you type most: refunds, how to export, how to reset a password.');
  } catch (e) {
    el.innerHTML = '<p style="color:var(--text-secondary)">' + escapeHtml(e.message) + '</p>';
  }
}

function crNew() { crEdit(null); }

function crEdit(id) {
  const r = id ? CR.replies.find(x => String(x.id) === String(id)) : null;
  const html =
    '<div class="form-group"><label>Title</label><input type="text" id="crTitle" value="' + escapeHtml(r ? r.title : '') + '"></div>' +
    '<div class="form-group"><label>Shortcut (optional)</label><input type="text" id="crShortcut" placeholder="refund" value="' +
      escapeHtml(r && r.shortcut ? r.shortcut : '') +
      '"><div style="font-size:12px;color:var(--text-muted)">Agents pick it by name in a reply; the shortcut is how you would say it.</div></div>' +
    '<div class="form-group"><label>The answer</label><textarea rows="8" id="crBody">' + escapeHtml(r ? r.body_md : '') + '</textarea>' +
      '<div style="font-size:12px;color:var(--text-muted)">Placeholders: {{contact.first_name}} {{ticket.number}} {{agent.first_name}} {{site.name}}</div></div>';
  showModal(r ? '💬 Edit saved answer' : '💬 New saved answer', html,
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="crSave(' + (id ? "'" + id + "'" : 'null') + ')">Save</button>', true);
}

async function crSave(id) {
  const body = {
    title: (document.getElementById('crTitle') || {}).value || '',
    shortcut: (document.getElementById('crShortcut') || {}).value || null,
    body_md: (document.getElementById('crBody') || {}).value || ''
  };
  if (!body.title.trim() || !body.body_md.trim()) { toast('A saved answer needs a title and some text', 'error'); return; }
  try {
    if (id) { await API.patch('/helpdesk/canned/' + id, body); }
    else { await API.post('/helpdesk/canned', body); }
    closeModal(); toast('Saved', 'success'); loadCanned();
  } catch (e) { toast(e.message, 'error'); }
}

async function crDelete(id) {
  const r = CR.replies.find(x => String(x.id) === String(id));
  if (!confirmThen('Delete "' + ((r && r.title) || 'this answer') + '"? The saved answer is removed; tickets that already used it keep their replies.')) return;
  try { await API.del('/helpdesk/canned/' + id); toast('Deleted', 'success'); loadCanned(); }
  catch (e) { toast(e.message, 'error'); }
}

TAB_RENDERERS['knowledge'] = () => pageHeader(
  'Knowledge Base',
  'Answers your team writes once — for customers, or for the team only',
  '<button class="btn btn-primary btn-sm" onclick="kbNew()">+ New article</button>'
) + '<div class="card" style="margin-bottom:16px"><div class="card-header">From solved tickets ' +
  '<span style="font-size:12px;color:var(--text-muted)">— answers that already helped somebody</span></div>' +
  '<div class="card-body" id="learnPanel"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div></div>' +
  '<div class="card" style="margin-bottom:16px"><div class="card-header">Draft it for me</div>' +
  '<div class="card-body">' +
    '<p style="color:var(--text-secondary);margin:0 0 8px">Describe the business in a sentence or two. The model drafts articles ' +
    '<strong>as drafts</strong> — nothing is published until you read it, and anything it does not know is marked ' +
    '<code>[confirm: …]</code> so the blank is obvious.</p>' +
    '<div class="form-group"><label>What do you do?</label>' +
      '<textarea rows="3" id="genAbout" placeholder="We sell weekly newsletter sponsorship to local businesses in Palm Bay."></textarea></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group" style="flex:1;min-width:150px"><label>Industry</label>' +
        '<input type="text" id="genIndustry" placeholder="local media"></div>' +
      '<div class="form-group" style="flex:1;min-width:150px"><label>Who are your customers?</label>' +
        '<input type="text" id="genAudience" placeholder="local business owners"></div>' +
      '<div class="form-group" style="width:110px"><label for="genCount">How many</label>' +
        '<input type="number" id="genCount" value="6" min="1" max="12"></div>' +
    '</div>' +
    '<div class="form-group"><label>What do people ask most? (optional)</label>' +
      '<textarea rows="2" id="genQuestions" placeholder="How much is a slot? When does it go out?"></textarea></div>' +
    '<div class="form-group"><label>File them under (optional)</label>' +
      '<input type="text" id="genSection" placeholder="Sponsorship"></div>' +
    '<button class="btn btn-primary btn-sm" id="genGo" onclick="kbGenerate()">Draft articles</button>' +
    '<div id="genOut" style="margin-top:10px"></div>' +
  '</div></div>' +
  '<div class="card" style="margin-bottom:16px"><div class="card-header">Sections — the menu of your help centre</div>' +
  '<div class="card-body" id="kbSections"><div class="loading-wrap"><div class="spinner"></div> Loading sections...</div></div></div>' +
  '<div id="kbTable"><div class="loading-wrap"><div class="spinner"></div> Loading articles...</div></div>' +
  '<div class="card" style="margin-top:16px"><div class="card-header">Saved answers ' +
    '<button class="btn btn-secondary btn-xs" style="float:right" onclick="crNew()">+ New saved answer</button>' +
  '</div><div class="card-body" id="crTable">' +
    '<div class="loading-wrap"><div class="spinner"></div> Loading saved answers...</div></div></div>';

TAB_LOADERS['knowledge'] = async () => {
  await loadKb();
  await loadCanned();
  await loadLearning();
};