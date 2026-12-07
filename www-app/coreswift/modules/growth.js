/* CoreSwift console module: growth
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


/* ===== GROWTH TAB (kanban t_95b5125d) ===== */
/* ── GROWTH (kanban t_95b5125d) ────────────────────────────────────────────────────────────────
   One screen for the thirteen growth tools. Every control calls the /api/growth route the same
   feature's MCP tool and API key reach, so the console is the first door and never a separate
   implementation. Nothing here is a mock: a button that cannot reach its route paints the app's own
   refusal. The per-screen help text lives in window.appGuidePages['growth'] below. */
const GROWTH = { deals: [], tags: [], stages: [], contacts: [], companies: [], pipelines: [], drafts: [], triggers: [] };

TAB_RENDERERS['growth'] = function growthRenderer() {
  const sec = (id, title, help, body) =>
    '<div style="background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:16px;margin-bottom:14px">' +
      '<h3 style="margin:0 0 4px;font-size:16px">' + title + '</h3>' +
      '<p style="margin:0 0 10px;color:var(--text-secondary);font-size:13px">' + help + '</p>' +
      body + '<div id="' + id + '" style="margin-top:10px;font-size:13px"></div></div>';
  const contactSel = '<select id="gContact" style="min-width:280px"><option value="">Choose a contact…</option></select>';
  const dealSel = '<select id="gDeal" style="min-width:280px"><option value="">Choose a deal…</option></select>';
  return pageHeader('Growth',
      'The thirteen growth tools: what to do next, what a reply should trigger, what a capture fills in, and what the pipeline will earn',
      '<button class="btn btn-secondary btn-sm" onclick="growthLoadAll(true)">\uD83D\uDD04 Reload</button>') +
    sec('gCapture', 'Capture behaviours',
      'On every new contact: fill empty company details from the email domain (a typed value is never overwritten), attach a city tag from the address, and store the campaign that produced the lead.',
      '<label><input type="checkbox" id="gSetEnrich" style="width:auto"> Fill empty company details from the domain</label><br>' +
      '<label><input type="checkbox" id="gSetCity" style="width:auto"> Tag contacts with their city</label> ' +
      '<input id="gSetPrefix" placeholder="City: " style="width:110px">' +
      '<br><label><input type="checkbox" id="gSetAttr" style="width:auto"> Store campaign / click attribution</label><br>' +
      '<button class="btn btn-primary btn-sm" onclick="growthSaveSettings()">Save capture settings</button>') +
    sec('gNext', 'What to do next with a deal',
      'Reads the deal\u2019s own state \u2014 days since the last touch, days in the stage, opens, clicks, lead score, open tasks \u2014 and names the next action with the numbers behind it.',
      dealSel + ' <button class="btn btn-primary btn-sm" onclick="growthNext()">What next?</button>') +
    sec('gTriggers', 'Keyword reply triggers',
      'A word in a customer\u2019s reply can apply a tag, move their open deal and return canned copy (for example: reply SAMPLE). Matching is case-insensitive and runs on every new inbound message. Edit a trigger to fix its word or copy, or pause it without losing the rule.',
      '<div id="gTriggerList"></div><hr style="border:0;border-top:1px solid var(--border);margin:10px 0">' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
      '<input id="gTrigWord" placeholder="keyword, e.g. SAMPLE" style="width:180px">' +
      '<select id="gTrigTag" style="min-width:150px"><option value="">No tag</option></select>' +
      '<select id="gTrigStage" style="min-width:170px"><option value="">No stage move</option></select>' +
      '<input id="gTrigSubject" placeholder="reply subject (optional)" style="width:220px"></div>' +
      '<textarea id="gTrigBody" placeholder="canned reply body (optional \u2014 left empty sends nothing)" style="width:100%;height:60px;margin-top:8px"></textarea>' +
      '<button class="btn btn-primary btn-sm" style="margin-top:8px" onclick="growthAddTrigger()">Add trigger</button> ' +
      '<button class="btn btn-ghost btn-sm" style="margin-top:8px" onclick="growthTestTrigger()">Test it against the chosen contact</button>') +
    sec('gEnrich', 'Lead enrichment',
      'Fills a contact\u2019s EMPTY company details from the email domain and this workspace\u2019s own company record: website from the domain, industry from a word in the domain or company name, size only from a stored company record. A typed value is reported as kept.',
      contactSel + ' <button class="btn btn-primary btn-sm" onclick="growthEnrich()">Enrich this contact</button>') +
    sec('gFit', 'AI fit scoring',
      'Scores how well a contact fits from its free text and capture answers (budget, urgency, decision-maker title, size, industry, a refusal) and moves the existing lead score by the result, with the reason in words.',
      contactSel.replace('gContact', 'gFitContact') + ' <button class="btn btn-primary btn-sm" onclick="growthFit()">Score fit</button>') +
    sec('gOutreach', 'AI-drafted outreach',
      'Drafts the first touch, or the three-message onboarding sequence, from the contact\u2019s own record. A draft sends nothing: a person presses Approve, and only then is the message queued on the account\u2019s automation lane.',
      contactSel.replace('gContact', 'gOutContact') + ' <select id="gOutKind"><option value="first_touch">First touch</option><option value="onboarding">Onboarding sequence</option></select> ' +
      '<button class="btn btn-primary btn-sm" onclick="growthDraft()">Draft</button>' +
      '<div id="gDraftList" style="margin-top:10px"></div>') +
    sec('gPrequal', 'Q1\u2013Q8 qualification form',
      'A public form with the eight questions and an answer\u2192tag map: an answer can apply a tag and move the deal, so the pipeline reflects what the prospect said. Share the path below.',
      '<div id="gPrequalList"></div><hr style="border:0;border-top:1px solid var(--border);margin:10px 0">' +
      '<input id="gPreSlug" placeholder="address, e.g. apply" style="width:180px"> ' +
      '<input id="gPreTitle" placeholder="Form title" style="width:260px"> ' +
      '<button class="btn btn-primary btn-sm" onclick="growthCreatePrequal()">Create form</button>') +
    sec('gSync', 'Which tags push to the capture app',
      'The whole-list switch stays where it is; this decides PER TAG. A tag switched off here is logged as skipped instead of pushed.',
      '<div id="gSyncList"></div>') +
    sec('gCity', 'Tag contacts by city',
      'Applies the city tag to every contact whose address holds a city. The tag is created once per city and never duplicated. New contacts are tagged as they arrive.',
      '<button class="btn btn-primary btn-sm" onclick="growthCity()">Tag every contact\u2019s city now</button>') +
    sec('gAttr', 'Lead-source attribution',
      'Records the campaign or click that produced a lead, not a free-text source. One row per contact; a later capture fills gaps without replacing what is known.',
      contactSel.replace('gContact', 'gAttrContact') +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px">' +
      '<input id="gAttrSource" placeholder="utm_source" style="width:150px">' +
      '<input id="gAttrMedium" placeholder="utm_medium" style="width:150px">' +
      '<input id="gAttrCampaign" placeholder="utm_campaign" style="width:170px">' +
      '<input id="gAttrUrl" placeholder="landing URL" style="width:220px"></div>' +
      '<button class="btn btn-primary btn-sm" style="margin-top:8px" onclick="growthAttribution()">Record attribution</button>' +
      '<button class="btn btn-ghost btn-sm" style="margin-top:8px" onclick="growthReadAttribution()">Read what is stored</button>') +
    sec('gTemplates', 'Recurring task templates',
      'A checklist that repeats: daily, weekly or monthly. Running it writes one task per item, due on the run date, and advances the schedule. A second run on the same date creates nothing.',
      '<div id="gTemplateList"></div><hr style="border:0;border-top:1px solid var(--border);margin:10px 0">' +
      '<input id="gTplName" placeholder="Template name" style="width:220px"> ' +
      '<select id="gTplCadence"><option value="weekly">Weekly</option><option value="daily">Daily</option><option value="monthly">Monthly</option></select>' +
      '<textarea id="gTplItems" placeholder="One task per line" style="width:100%;height:60px;margin-top:8px"></textarea>' +
      '<button class="btn btn-primary btn-sm" style="margin-top:8px" onclick="growthCreateTemplate()">Create template</button>') +
    sec('gForecast', 'Pipeline revenue forecast',
      'Open value in each stage \u00d7 that stage\u2019s historical win rate, with the sample size and the fallback rule shown beside every number.',
      '<select id="gForecastPipe" style="min-width:240px"><option value="">Choose a pipeline…</option></select> ' +
      '<button class="btn btn-primary btn-sm" onclick="growthForecast()">Forecast</button>') +
    sec('gReport', 'Client monthly report',
      'Leads by source, calls and minutes, review requests sent, and the rankings of the client\u2019s top deals and contacts \u2014 shareable as a link the client opens without signing in.',
      '<select id="gReportCompany" style="min-width:260px"><option value="">Choose a client company…</option></select> ' +
      '<input id="gReportMonth" placeholder="2026-12" style="width:100px"> ' +
      '<button class="btn btn-primary btn-sm" onclick="growthReport()">Show report</button> ' +
      '<button class="btn btn-secondary btn-sm" onclick="growthShareReport()">Create share link</button>');
};

TAB_LOADERS['growth'] = function () { growthLoadAll(false); };

async function growthLoadAll(force) {
  try {
    const [deals, tags, pipes, contacts, companies, settings, triggers, prequal, sync, templates] =
      await Promise.all([
        API.get('/deals?status=open&per_page=100').catch(() => ({ deals: [] })),
        API.get('/tags').catch(() => ({ tags: [] })),
        API.get('/pipelines').catch(() => ({ pipelines: [] })),
        API.get('/contacts?limit=100').catch(() => ({ contacts: [] })),
        API.get('/companies').catch(() => ({ companies: [] })),
        API.get('/growth/settings').catch(() => null),
        API.get('/growth/keyword-triggers').catch(() => ({ triggers: [] })),
        API.get('/growth/prequal').catch(() => ({ forms: [] })),
        API.get('/growth/sync-tags?app=funnelswift').catch(() => ({ app: 'funnelswift', tags: [] })),
        API.get('/growth/task-templates').catch(() => ({ templates: [] })),
      ]);
    GROWTH.deals = deals.deals || [];
    GROWTH.tags = tags.tags || [];
    GROWTH.pipelines = pipes.pipelines || [];
    GROWTH.contacts = contacts.contacts || [];
    GROWTH.companies = companies.companies || [];
    GROWTH.stages = [];
    GROWTH.pipelines.forEach(p => (p.stages || []).forEach(s => GROWTH.stages.push({ id: s.id, name: (p.pipeline ? p.pipeline.name + ' — ' : '') + (s.name || '') })));
    const opts = (rows, label, value) => rows.map(r => '<option value="' + escapeHtml(String(r[value])) + '">' + escapeHtml(r[label]) + '</option>').join('');
    const dealOpts = opts(GROWTH.deals, 'name', 'id');
    const contactOpts = GROWTH.contacts.map(c => '<option value="' + escapeHtml(c.id) + '">' + escapeHtml(((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id) + '</option>').join('');
    const tagOpts = opts(GROWTH.tags, 'name', 'id');
    const stageOpts = opts(GROWTH.stages, 'name', 'id');
    const pipeOpts = GROWTH.pipelines.map(p => '<option value="' + escapeHtml(p.pipeline.id) + '">' + escapeHtml(p.pipeline.name) + '</option>').join('');
    const coOpts = opts(GROWTH.companies, 'name', 'id');
    const set = (id, html, keepFirst) => { const el = document.getElementById(id); if (el) el.innerHTML = (keepFirst && el.querySelector('option') ? el.querySelector('option').outerHTML : '') + html; };
    ['gDeal'].forEach(id => set(id, dealOpts, true));
    ['gContact', 'gFitContact', 'gOutContact', 'gAttrContact'].forEach(id => set(id, contactOpts, true));
    set('gTrigTag', tagOpts, true);
    set('gTrigStage', stageOpts, true);
    set('gForecastPipe', pipeOpts, true);
    set('gReportCompany', coOpts, true);
    if (settings) {
      const on = (id, v) => { const el = document.getElementById(id); if (el) el.checked = !!v; };
      on('gSetEnrich', settings.enrichment_enabled);
      on('gSetCity', settings.city_tags_enabled);
      on('gSetAttr', settings.attribution_enabled);
      const p = document.getElementById('gSetPrefix'); if (p) p.value = settings.city_tag_prefix || '';
    }
    growthRenderTriggers(triggers.triggers || []);
    growthRenderPrequal(prequal.forms || []);
    growthRenderSync(sync);
    growthRenderTemplates(templates.templates || []);
  } catch (e) {
    const el = document.getElementById('gCapture');
    if (el) el.innerHTML = '<span style="color:var(--error)">' + escapeHtml(e.message) + '</span>';
  }
}

function growthRenderTriggers(rows) {
  const el = document.getElementById('gTriggerList');
  GROWTH.triggers = rows || [];
  if (!el) return;
  if (!rows.length) { el.innerHTML = '<span style="color:var(--text-secondary)">No reply trigger yet.</span>'; return; }
  el.innerHTML = '<table style="width:100%;border-collapse:collapse;font-size:13px"><tr><th align="left">Keyword</th><th align="left">Tag</th><th align="left">Stage</th><th align="left">Reply</th><th align="left">Fired</th><th align="left">State</th><th></th></tr>' +
    rows.map(t => {
      const tag = (GROWTH.tags.find(x => x.id === t.tag_id) || {}).name || '—';
      const stage = (GROWTH.stages.find(x => x.id === t.stage_id) || {}).name || '—';
      return '<tr><td><strong>' + escapeHtml(t.keyword) + '</strong></td><td>' + escapeHtml(tag) + '</td><td>' + escapeHtml(stage) + '</td><td>' + (t.reply_body ? 'yes' : '—') + '</td><td>' + (t.times_fired || 0) + '</td>' +
        '<td>' + (t.is_active === false ? '<span class="badge badge-muted">paused</span>' : '<span class="badge badge-success">on</span>') + '</td>' +
        '<td>' +
        '<button class="btn btn-ghost btn-xs" onclick="growthEditTrigger(\'' + t.id + '\')">Edit</button>' +
        '<button class="btn btn-ghost btn-xs" onclick="growthToggleTrigger(\'' + t.id + '\',' + (t.is_active === false ? 'true' : 'false') + ')">' + (t.is_active === false ? 'Activate' : 'Pause') + '</button>' +
        '<button class="btn btn-ghost btn-xs" onclick="growthDeleteTrigger(\'' + t.id + '\')">Remove</button></td></tr>';
    }).join('') + '</table>';
}

function growthRenderPrequal(rows) {
  const el = document.getElementById('gPrequalList');
  if (!el) return;
  if (!rows.length) { el.innerHTML = '<span style="color:var(--text-secondary)">No form yet — create one below.</span>'; return; }
  el.innerHTML = rows.map(f =>
    '<div style="display:flex;gap:10px;align-items:center;flex-wrap:wrap;padding:4px 0">' +
    '<strong>' + escapeHtml(f.title) + '</strong><span style="color:var(--text-secondary)">' + f.submissions + ' answer(s)</span>' +
    '<code style="font-size:12px">' + escapeHtml(f.public_path) + '</code>' +
    '<button class="btn btn-ghost btn-xs" onclick="growthCopy(\'' + escapeHtml(f.public_path) + '\')">Copy path</button>' +
    '<button class="btn btn-ghost btn-xs" onclick="window.open(\'' + escapeHtml(f.public_path) + '\',\'_blank\')">Open form</button>' +
    // PATCH /api/growth/prequal/:id — the form an operator creates could not be paused, renamed or
    // reactivated from anywhere (the route had no console caller, kanban t_19b1ae8a).
    '<button class="btn btn-ghost btn-xs" onclick="growthRenamePrequal(\'' + f.id + '\',\'' + escapeHtml(String(f.title).replace(/'/g, "\\'")) + '\')">Rename</button>' +
    (f.is_active === false
      ? '<button class="btn btn-ghost btn-xs" onclick="growthTogglePrequal(\'' + f.id + '\',false)">Activate</button>'
      : '<button class="btn btn-ghost btn-xs" onclick="growthTogglePrequal(\'' + f.id + '\',true)">Pause</button>') +
    '<span style="color:var(--text-secondary);font-size:12px">' + (f.is_active === false ? 'paused' : 'live') + '</span></div>'
  ).join('');
}

function growthRenderSync(sync) {
  const el = document.getElementById('gSyncList');
  if (!el) return;
  const rows = (sync && sync.tags) || [];
  if (!rows.length) { el.innerHTML = '<span style="color:var(--text-secondary)">No tags in this workspace.</span>'; return; }
  el.innerHTML = rows.map(t =>
    '<label style="display:inline-block;min-width:220px;margin:2px 10px 2px 0"><input type="checkbox" style="width:auto" ' + (t.enabled ? 'checked' : '') +
    ' onchange="growthSetSync(\'' + escapeHtml(t.name).replace(/'/g, "\\'") + '\', this.checked)"> ' + escapeHtml(t.name) + '</label>'
  ).join('');
}

function growthRenderTemplates(rows) {
  const el = document.getElementById('gTemplateList');
  if (!el) return;
  if (!rows.length) { el.innerHTML = '<span style="color:var(--text-secondary)">No recurring checklist yet.</span>'; return; }
  el.innerHTML = rows.map(t =>
    '<div style="display:flex;gap:10px;align-items:center;flex-wrap:wrap;padding:4px 0">' +
    '<strong>' + escapeHtml(t.name) + '</strong><span style="color:var(--text-secondary)">' + escapeHtml(t.cadence) + ', next ' + escapeHtml(String(t.next_run_on)) + ', ran ' + (t.runs || 0) + ' time(s)</span>' +
    '<button class="btn btn-ghost btn-xs" onclick="growthRunTemplate(\'' + t.id + '\')">Run now</button>' +
    // PATCH / DELETE /api/growth/task-templates/:id — a template could be created and run but never
    // renamed or removed from any screen (kanban t_19b1ae8a).
    '<button class="btn btn-ghost btn-xs" onclick="growthRenameTemplate(\'' + t.id + '\',\'' + escapeHtml(String(t.name).replace(/'/g, "\\'")) + '\')">Rename</button>' +
    '<button class="btn btn-ghost btn-xs" onclick="growthDeleteTemplate(\'' + t.id + '\',\'' + escapeHtml(String(t.name).replace(/'/g, "\\'")) + '\')">Delete</button>' +
    '<span style="color:var(--text-secondary);font-size:12px">' + (t.is_active === false ? 'paused' : 'active') + '</span></div>'
  ).join('');
}

function growthOut(id, html, err) {
  const el = document.getElementById(id);
  if (!el) return;
  el.innerHTML = '<pre style="white-space:pre-wrap;margin:0;font-family:inherit;color:' + (err ? 'var(--error)' : 'var(--text-primary)') + '">' + escapeHtml(html) + '</pre>';
}

function growthCopy(text) {
  try { navigator.clipboard.writeText(location.origin + text); toast('Copied', 'success'); }
  catch (e) { toast(text, 'info'); }
}

window.growthSaveSettings = async function () {
  try {
    await API.put('/growth/settings', {
      enrichment_enabled: document.getElementById('gSetEnrich').checked,
      city_tags_enabled: document.getElementById('gSetCity').checked,
      attribution_enabled: document.getElementById('gSetAttr').checked,
      city_tag_prefix: document.getElementById('gSetPrefix').value,
    });
    toast('Capture settings saved', 'success');
  } catch (e) { toast(e.message, 'error'); }
};

window.growthNext = async function () {
  const id = (document.getElementById('gDeal') || {}).value;
  if (!id) { toast('Choose a deal first', 'error'); return; }
  try {
    const r = await API.get('/growth/next-best-action/' + id);
    growthOut('gNext', r.recommendation.title + '\n' + r.recommendation.reason + '\nUrgency: ' + r.recommendation.urgency +
      '\n\nInputs: ' + JSON.stringify(r.inputs, null, 1));
  } catch (e) { growthOut('gNext', e.message, true); }
};

window.growthAddTrigger = async function () {
  const body = {
    keyword: (document.getElementById('gTrigWord') || {}).value || '',
    tag_id: (document.getElementById('gTrigTag') || {}).value || null,
    stage_id: (document.getElementById('gTrigStage') || {}).value || null,
    reply_subject: (document.getElementById('gTrigSubject') || {}).value || null,
    reply_body: (document.getElementById('gTrigBody') || {}).value || null,
  };
  if (!body.keyword.trim()) { toast('A keyword is required', 'error'); return; }
  try { await API.post('/growth/keyword-triggers', body); toast('Trigger saved', 'success'); growthLoadAll(true); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthDeleteTrigger = async function (id) {
  try { await API.del('/growth/keyword-triggers/' + id); growthLoadAll(true); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthToggleTrigger = async function (id, makeActive) {
  // PATCH /api/growth/keyword-triggers/:id had no console caller: a live rule could be created and
  // removed but never paused, so the only way to stop a rule firing was to delete it and lose its
  // copy. Reachable from the State column.
  try {
    await API.patch('/growth/keyword-triggers/' + encodeURIComponent(id), { is_active: !!makeActive });
    toast(makeActive ? 'Trigger active' : 'Trigger paused', 'success');
    growthLoadAll(true);
  } catch (e) { toast(e.message || String(e), 'error'); }
};

window.growthEditTrigger = function (id) {
  const t = (GROWTH.triggers || []).find(x => String(x.id) === String(id));
  if (!t) { toast('That trigger is no longer on this screen — reload the tab', 'error'); return; }
  const esc = v => escapeHtml(v == null ? '' : String(v)).replace(/"/g, '&quot;');
  showModal('Edit the trigger "' + t.keyword + '"',
    '<div class="form-group"><label>Keyword</label><input type="text" id="gTrigEditWord" value="' + esc(t.keyword) + '"></div>' +
    '<div class="form-group"><label>Reply subject (optional)</label><input type="text" id="gTrigEditSubject" value="' + esc(t.reply_subject) + '"></div>' +
    '<div class="form-group"><label>Reply body (optional)</label><textarea id="gTrigEditBody" style="height:70px">' + esc(t.reply_body) + '</textarea></div>' +
    '<div class="form-group"><label><input type="checkbox" id="gTrigEditOn" style="width:auto"' + (t.is_active === false ? '' : ' checked') + '> Fires on new inbound replies</label></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">Changing the word or the copy keeps the tag and the stage move attached to this trigger. Save with the box unticked to stop it firing without losing the rule.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="gTrigEditSave">Save changes</button>');
  document.getElementById('gTrigEditSave').onclick = async function () {
    const word = (document.getElementById('gTrigEditWord').value || '').trim();
    if (!word) { toast('A keyword is required', 'error'); return; }
    try {
      await API.patch('/growth/keyword-triggers/' + encodeURIComponent(id), {
        keyword: word,
        reply_subject: (document.getElementById('gTrigEditSubject').value || '').trim() || null,
        reply_body: (document.getElementById('gTrigEditBody').value || '').trim() || null,
        is_active: document.getElementById('gTrigEditOn').checked
      });
      closeModal(); toast('Trigger updated', 'success'); growthLoadAll(true);
    } catch (e) { toast(e.message || String(e), 'error'); }
  };
};

window.growthTestTrigger = async function () {
  const contact = (document.getElementById('gContact') || {}).value;
  const text = (document.getElementById('gTrigWord') || {}).value || '';
  if (!contact) { toast('Choose a contact in the Enrichment card to test against', 'error'); return; }
  try {
    const r = await API.post('/growth/keyword-triggers/evaluate', { contact_id: contact, text: text });
    growthOut('gTriggers', 'Fired ' + r.count + ' trigger(s):\n' + JSON.stringify(r.fired, null, 1));
  } catch (e) { growthOut('gTriggers', e.message, true); }
};

window.growthEnrich = async function () {
  const id = (document.getElementById('gContact') || {}).value;
  if (!id) { toast('Choose a contact', 'error'); return; }
  try {
    const r = await API.post('/growth/enrich/' + id, {});
    growthOut('gEnrich', 'Website: ' + (r.website || '—') + '\nIndustry: ' + (r.industry || '—') + '\nSize: ' + (r.size || '—') +
      '\nFilled: ' + (r.filled.join(', ') || 'nothing') + '\nKept (typed): ' + (r.kept.join(', ') || 'none'));
  } catch (e) { growthOut('gEnrich', e.message, true); }
};

window.growthFit = async function () {
  const id = (document.getElementById('gFitContact') || {}).value;
  if (!id) { toast('Choose a contact', 'error'); return; }
  try {
    const r = await API.post('/growth/fit/' + id, {});
    growthOut('gFit', r.points + ' points — ' + r.reason + '\nScore ' + r.previous_score + ' → ' + r.score + ' (' + r.category + ')');
  } catch (e) { growthOut('gFit', e.message, true); }
};

window.growthDraft = async function () {
  const id = (document.getElementById('gOutContact') || {}).value;
  if (!id) { toast('Choose a contact', 'error'); return; }
  const kind = (document.getElementById('gOutKind') || {}).value || 'first_touch';
  try {
    await API.post('/growth/outreach/draft', { contact_id: id, kind: kind });
    await growthLoadDrafts(id);
    toast('Drafted — nothing sent until you approve', 'success');
  } catch (e) { toast(e.message, 'error'); }
};

async function growthLoadDrafts(contactId) {
  const el = document.getElementById('gDraftList');
  if (!el) return;
  try {
    const r = await API.get('/growth/outreach?contact_id=' + contactId);
    GROWTH.drafts = r.drafts || [];
    if (!GROWTH.drafts.length) { el.innerHTML = '<span style="color:var(--text-secondary)">No draft yet.</span>'; return; }
    el.innerHTML = GROWTH.drafts.map(d =>
      '<div style="border:1px solid var(--border);border-radius:8px;padding:8px;margin-bottom:6px">' +
      '<strong>' + escapeHtml(d.subject) + '</strong> <span style="color:var(--text-secondary)">(' + escapeHtml(d.kind) + ' step ' + d.step + ', ' + escapeHtml(d.status) + ')</span>' +
      '<div style="white-space:pre-wrap;font-size:12px;color:var(--text-secondary);margin:4px 0">' + escapeHtml(d.body) + '</div>' +
      (d.status === 'draft' ? '<button class="btn btn-primary btn-xs" onclick="growthApprove(\'' + d.id + '\',\'' + contactId + '\')">Approve &amp; queue</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="growthDiscard(\'' + d.id + '\',\'' + contactId + '\')">Discard</button>' : '') +
      '</div>').join('');
  } catch (e) { el.innerHTML = '<span style="color:var(--error)">' + escapeHtml(e.message) + '</span>'; }
}

window.growthApprove = async function (id, contactId) {
  try { const r = await API.post('/growth/outreach/' + id + '/approve', {}); toast('Queued to ' + r.to, 'success'); growthLoadDrafts(contactId); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthDiscard = async function (id, contactId) {
  try { await API.post('/growth/outreach/' + id + '/discard', {}); growthLoadDrafts(contactId); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthCreatePrequal = async function () {
  const slug = (document.getElementById('gPreSlug') || {}).value || '';
  const title = (document.getElementById('gPreTitle') || {}).value || '';
  if (!slug || !title) { toast('An address and a title are required', 'error'); return; }
  try { const r = await API.post('/growth/prequal', { slug: slug, title: title }); toast('Form live at ' + r.public_path, 'success'); growthLoadAll(true); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthSetSync = async function (tagName, enabled) {
  try { await API.put('/growth/sync-tags', { app: 'funnelswift', tag_name: tagName, enabled: enabled }); toast('Saved for ' + tagName, 'success'); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthCity = async function () {
  try { const r = await API.post('/growth/city-tags/apply', {}); toast(r.tagged + ' contact(s) tagged', 'success'); growthOut('gCity', 'Tags: ' + (r.tags.join(', ') || 'none')); }
  catch (e) { growthOut('gCity', e.message, true); }
};

window.growthAttribution = async function () {
  const id = (document.getElementById('gAttrContact') || {}).value;
  if (!id) { toast('Choose a contact', 'error'); return; }
  const body = {
    contact_id: id,
    utm_source: (document.getElementById('gAttrSource') || {}).value || null,
    utm_medium: (document.getElementById('gAttrMedium') || {}).value || null,
    utm_campaign: (document.getElementById('gAttrCampaign') || {}).value || null,
    landing_url: (document.getElementById('gAttrUrl') || {}).value || null,
  };
  try { await API.post('/growth/attribution', body); toast('Attribution recorded', 'success'); }
  catch (e) { growthOut('gAttr', e.message, true); }
};

window.growthReadAttribution = async function () {
  const id = (document.getElementById('gAttrContact') || {}).value;
  if (!id) { toast('Choose a contact', 'error'); return; }
  try { const r = await API.get('/growth/attribution/' + id); growthOut('gAttr', JSON.stringify(r.attribution, null, 1)); }
  catch (e) { growthOut('gAttr', e.message, true); }
};

window.growthCreateTemplate = async function () {
  const name = (document.getElementById('gTplName') || {}).value || '';
  const cadence = (document.getElementById('gTplCadence') || {}).value || 'weekly';
  const items = ((document.getElementById('gTplItems') || {}).value || '').split('\n').map(s => s.trim()).filter(Boolean);
  if (!name || !items.length) { toast('A name and at least one item are required', 'error'); return; }
  try { await API.post('/growth/task-templates', { name: name, cadence: cadence, items: items }); toast('Template created', 'success'); growthLoadAll(true); }
  catch (e) { toast(e.message, 'error'); }
};

window.growthRunTemplate = async function (id) {
  try { const r = await API.post('/growth/task-templates/' + id + '/run', {}); toast(r.tasks_created + ' task(s) created, next ' + r.next_run_on, 'success'); growthLoadAll(true); }
  catch (e) { toast(e.message, 'error'); }
};

// Rename / pause a qualification form. The endpoint takes a partial body (COALESCE), so the two
// controls never touch the questions an operator already wrote.
// Naming a form happens in the console's own dialog (t_9d56667e): a labelled field, and a refusal
// in words rather than a silent no-op where a browser blocks prompt().
window.growthRenamePrequal = function (id, current) {
  showModal('Rename this qualification form',
    '<p class="config-desc">The name is what this screen lists and what the form page is titled.</p>' +
    '<div class="form-group"><label for="gPqName">Form name</label>' +
    '<input type="text" id="gPqName" maxlength="120" value="' + escapeHtmlAttr(String(current || '')) + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="growthRenamePrequalSave(\'' + escapeHtmlAttr(String(id)) + '\')">Save name</button>');
  var el = document.getElementById('gPqName');
  if (el) { el.focus(); if (el.select) el.select(); }
};
window.growthRenamePrequalSave = async function (id) {
  var el = document.getElementById('gPqName');
  var title = ((el && el.value) || '').trim();
  if (!title) { toast('Give the form a name first.', 'error'); if (el) el.focus(); return; }
  try {
    await API.patch('/growth/prequal/' + id, { title: title });
    closeModal();
    toast('Form renamed', 'success');
    growthLoadAll(true);
  } catch (e) { toast('Could not rename the form: ' + ((e && e.message) || e), 'error'); }
};

window.growthTogglePrequal = async function (id, isActive) {
  try {
    await API.patch('/growth/prequal/' + id, { is_active: !isActive });
    toast(!isActive ? 'Form paused — the link now says it is closed' : 'Form live again', 'success');
    growthLoadAll(true);
  } catch (e) { toast(e.message, 'error'); }
};

// Renaming a recurring checklist happens in the console's own dialog (t_9d56667e).
window.growthRenameTemplate = function (id, current) {
  showModal('Rename this recurring checklist',
    '<p class="config-desc">The name is what this screen lists; the items and the cadence stay as they are.</p>' +
    '<div class="form-group"><label for="gTplNewName">Checklist name</label>' +
    '<input type="text" id="gTplNewName" maxlength="120" value="' + escapeHtmlAttr(String(current || '')) + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="growthRenameTemplateSave(\'' + escapeHtmlAttr(String(id)) + '\')">Save name</button>');
  var el = document.getElementById('gTplNewName');
  if (el) { el.focus(); if (el.select) el.select(); }
};
window.growthRenameTemplateSave = async function (id) {
  var el = document.getElementById('gTplNewName');
  var name = ((el && el.value) || '').trim();
  if (!name) { toast('Give the checklist a name first.', 'error'); if (el) el.focus(); return; }
  try {
    await API.patch('/growth/task-templates/' + id, { name: name });
    closeModal();
    toast('Checklist renamed', 'success');
    growthLoadAll(true);
  } catch (e) { toast('Could not rename the checklist: ' + ((e && e.message) || e), 'error'); }
};

window.growthDeleteTemplate = async function (id, name) {
  if (!confirmThen('Delete the recurring checklist "' + name + '"? Open tasks it already created are removed with it; completed ones stay.')) return;
  try {
    const r = await API.del('/growth/task-templates/' + id);
    const n = (r && r.tasks_removed) || 0;
    toast(n ? 'Checklist deleted — ' + n + ' open task(s) removed' : 'Checklist deleted', 'success');
    growthLoadAll(true);
  }
  catch (e) { toast(e.message, 'error'); }
};

window.growthForecast = async function () {
  const id = (document.getElementById('gForecastPipe') || {}).value;
  if (!id) { toast('Choose a pipeline', 'error'); return; }
  try {
    const r = await API.get('/growth/forecast?pipeline_id=' + id);
    let out = 'Pipeline: ' + r.pipeline + '\n\n';
    r.stages.forEach(s => {
      out += s.stage + ': ' + s.open_deals + ' open, value ' + s.open_value + ', win rate ' + (s.historical_win_rate * 100).toFixed(1) + '% (' + s.basis + ') → expected ' + s.expected_value + '\n';
    });
    out += '\nOpen value ' + r.totals.open_value + ', expected ' + r.totals.expected_value + '\nAssumptions: ' + r.assumptions.method + '; ' + r.assumptions.win_rate + '; ' + r.assumptions.fallback;
    growthOut('gForecast', out);
  } catch (e) { growthOut('gForecast', e.message, true); }
};

window.growthReport = async function () {
  const id = (document.getElementById('gReportCompany') || {}).value;
  if (!id) { toast('Choose a client company', 'error'); return; }
  const month = (document.getElementById('gReportMonth') || {}).value || '';
  try {
    const r = await API.get('/growth/client-report/' + id + (month ? '?month=' + encodeURIComponent(month) : ''));
    growthOut('gReport', r.client.name + ' — ' + r.month + '\nLeads: ' + r.leads.total + ' (' + r.leads.by_source.map(s => s.source + ':' + s.count).join(', ') + ')\n' +
      'Calls: ' + r.calls.total + ' (' + r.calls.minutes + ' min)\nReviews asked: ' + r.reviews.asked + '\n' +
      'Top deals: ' + r.rankings.top_deals.map(d => d.deal + ' ' + d.value).join('; '));
  } catch (e) { growthOut('gReport', e.message, true); }
};

window.growthShareReport = async function () {
  const id = (document.getElementById('gReportCompany') || {}).value;
  if (!id) { toast('Choose a client company', 'error'); return; }
  const month = (document.getElementById('gReportMonth') || {}).value || '';
  try {
    const r = await API.post('/growth/client-report/' + id + '/share', { month: month || null });
    growthOut('gReport', 'Share link: ' + location.origin + r.public_path);
    growthCopy(r.public_path);
  } catch (e) { growthOut('gReport', e.message, true); }
};