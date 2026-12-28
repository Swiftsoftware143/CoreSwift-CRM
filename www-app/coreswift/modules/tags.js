/* CoreSwift console module: tags
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- LEAD SCORING
let SC_CONTACTS = [];
let SC_CID = '';

// THE SCORING EVENTS a workspace can price (lead-scoring spec, 2026-12-28). The seeded criteria
// are on every account; the list is what the Add Criterion picker offers so nobody has to type an
// event name. Values are the event_type the engine reads.
const SC_EVENTS = [
  ['link_clicked', 'Link clicked'],
  ['pricing_click', 'Pricing click'],
  ['survey_click', 'Survey click'],
  ['campaign_completed', 'Campaign completed'],
  ['booking_completed', 'Booking booked'],
  ['quote_requested', 'Quote request'],
  ['reply_received', 'Replied to email'],
  ['missed_appointment', 'Missed appointment'],
  ['form_submit', 'Form submitted'],
  ['web_visit', 'Website visit'],
  ['deal_closed', 'Deal closed'],
  ['email_opened', 'Email opened (scores 0)'],
];
function scEventLabel(ev) {
  var hit = SC_EVENTS.filter(function (e) { return e[0] === ev; })[0];
  return hit ? hit[1] : ev;
}
function scBandLabel(b) {
  var m = { hot: 'Hot', warm: 'Warm', cool: 'Cool', cold: 'Cold' };
  return m[String(b || '').toLowerCase()] || (b || '\u2014');
}
function scEventOptions(selected) {
  return SC_EVENTS.map(function (e) {
    return '<option value="' + escapeHtmlAttr(e[0]) + '"' + (e[0] === selected ? ' selected' : '') + '>' +
      escapeHtml(e[1]) + '</option>';
  }).join('');
}
async function scSaveRulePoints(id) {
  const el = document.getElementById('scPts_' + id);
  if (!el) return;
  const pts = parseInt(el.value, 10);
  if (isNaN(pts)) { toast('Enter a number of points', 'error'); return; }
  try {
    await API.patch('/scoring/rules/' + id, { points: Math.abs(pts) });
    toast('Points saved', 'success'); loadScoringTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
async function scToggleRule(id, on) {
  try {
    await API.patch('/scoring/rules/' + id, { is_active: !!on });
    toast(on ? 'Criterion switched on' : 'Criterion switched off', 'success'); loadScoringTab();
  } catch (e) { toast('Update failed: ' + e.message, 'error'); }
}

function scoringShell() {
  return pageHeader('Lead Scoring', 'Score leads from real rules, thresholds and history',
    '<button class="btn btn-primary btn-sm" onclick="scNewRule()">+ Add Criterion</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="scNewThreshold()">+ Add Threshold</button>') +
  '<div id="scContent"><div class="loading-wrap"><div class="spinner"></div> Loading scoring engine...</div></div>' +
  '<div id="scWebhooksWrap" style="margin-top:16px"></div>';
}
async function loadScoringTab() {
  const el = document.getElementById('scContent');
  if (!el) return;
  try {
    const rules = famList(await API.get('/scoring/rules'), 'rules');
    const thresholds = famList(await API.get('/scoring/thresholds'), 'thresholds');
    const dist = famList(await API.get('/scoring/distribution'), 'distribution');
    try { SC_CONTACTS = famList(await API.get('/contacts'), 'contacts'); } catch (_) {}
    let h = card('Score Criteria — ' + rules.length + ' rule(s). Points rank a contact 0\u2013100 = fit (max 30) + engagement (max 70). Bands: Hot 70+, Warm 40\u201369, Cool 15\u201339, Cold under 15. Points count fully for 14 days, half until day 30, then fade out.',
      dataTable(['Rule', 'Event', 'Points', 'On', 'Actions'],
        rules.map(function (r) {
          return [
            fh(r.name) + (r.is_default ? ' <span class="badge badge-muted">default</span>' : '') + (r.direction === 'subtract' ? ' <span class="badge badge-muted">minus</span>' : ''),
            fh(scEventLabel(r.event_type)),
            '<input type="number" id="scPts_' + r.id + '" value="' + (r.points || 0) + '" min="0" style="width:72px;padding:4px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"> ' +
              '<button class="btn btn-secondary btn-xs" onclick="scSaveRulePoints(\'' + r.id + '\')">Save</button>',
            '<button class="btn btn-ghost btn-xs" onclick="scToggleRule(\'' + r.id + '\', ' + (r.is_active ? 'false' : 'true') + ')">' +
              (r.is_active ? '<span class="badge badge-success">on</span>' : '<span class="badge badge-muted">off</span>') + '</button>',
            '<button class="btn btn-ghost btn-xs" onclick="scDeleteRule(\'' + r.id + '\')">Delete</button>'
          ];
        }), 'No scoring rules yet — add a criterion.'), '');
    h += '<br>' + card('Score Thresholds', dataTable(['Min', 'Max', 'Action', 'Active', 'Actions'],
      thresholds.map(function (t) {
        return [t.min_score, t.max_score, fh(t.action),
          t.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">off</span>',
          '<button class="btn btn-ghost btn-xs" onclick="scDeleteThreshold(\'' + t.id + '\')">Delete</button>'];
      }), 'No thresholds — add one to automate stage moves.'), '');
    const dtot = dist.reduce(function (a, x) { return a + (x[1] || 0); }, 0);
    h += '<br>' + card('Score Distribution (live scores for this account)',
      dist.length
        ? '<div style="display:flex;gap:10px;flex-wrap:wrap">' + dist.map(function (x) {
            const pct = dtot ? Math.round((x[1] / dtot) * 100) : 0;
            return '<div class="stat-card"><div class="stat-value">' + x[1] + '</div><div class="stat-label">' +
              escapeHtml(String(x[0])) + ' (' + pct + '%)</div></div>';
          }).join('') + '</div>'
        : '<div class="empty-state"><div class="empty-icon">🎯</div><h3>No scored contacts yet</h3>' +
          '<p>Pick a contact below and recalculate to create real score rows.</p></div>', '');
    h += '<br>' + card('Contact score tools',
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div><label for="scContact" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Contact</label>' +
        '<select id="scContact" style="padding:8px;min-width:280px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          (SC_CONTACTS.length ? SC_CONTACTS.slice(0, 300).map(function (c) {
            const nm = c.name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
            return '<option value="' + c.id + '">' + escapeHtml(nm) + '</option>';
          }).join('') : '<option value="">No contacts available</option>') +
        '</select></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="scLoadContact()">Load score</button>' +
        '<button class="btn btn-secondary btn-sm" onclick="scLoadHistory()">History</button>' +
      '</div>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap;margin-top:12px">' +
        '<div><label for="scEvent" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Recalculate on event</label>' +
        '<select id="scEvent" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          scEventOptions('link_clicked') + '</select></div>' +
        '<button class="btn btn-primary btn-sm" onclick="scRecalc()">Recalculate score</button>' +
      '</div>' +
      '<div id="scContactOut" style="margin-top:12px"></div>', '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Lead Scoring', e); }
}
function scNewRule() {
  showModal('Add Scoring Criterion',
    '<div class="form-group"><label for="srEvent">What happened</label><select id="srEvent" onchange="scRuleNameHint()">' +
      scEventOptions('link_clicked') + '</select></div>' +
    '<div class="form-group"><label for="srName">Name</label><input type="text" id="srName" placeholder="Link clicked"></div>' +
    '<div class="form-group"><label for="srPoints">Points</label><input type="number" id="srPoints" value="5" min="0"></div>' +
    '<div class="form-group"><label for="srDir">Direction</label><select id="srDir"><option value="add">Add</option>' +
      '<option value="subtract">Subtract</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="scCreateRule()">Add</button>');
  scRuleNameHint();
}
function scRuleNameHint() {
  const sel = document.getElementById('srEvent'), nm = document.getElementById('srName');
  if (sel && nm && !nm.value.trim()) nm.placeholder = scEventLabel(sel.value);
}
async function scCreateRule() {
  const ev = (document.getElementById('srEvent').value || '').trim();
  const name = (document.getElementById('srName').value || '').trim() || scEventLabel(ev);
  if (!name || !ev) { toast('Pick what happened and give it a name', 'error'); return; }
  try {
    await API.post('/scoring/rules', {
      name: name, event_type: ev,
      points: parseInt(document.getElementById('srPoints').value, 10) || 0,
      direction: document.getElementById('srDir').value
    });
    closeModal(); toast('Criterion added', 'success'); loadScoringTab();
  } catch (e) { toast('Add failed: ' + e.message, 'error'); }
}
function scDeleteRule(id) {
  confirmThen('Delete this criterion?', function () {
    API.del('/scoring/rules/' + id)
      .then(function () { toast('Rule deleted', 'success'); loadScoringTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
function scNewThreshold() {
  (async function () {
    let pipes = [];
    try { pipes = famList(await API.get('/pipelines'), 'pipelines').map(function (p) { return p.pipeline || p; }); } catch (e) {}
    showModal('Add Score Threshold',
      '<div class="form-group"><label>Pipeline</label><select id="thPipeline" onchange="scLoadStages()">' +
        (pipes.length ? pipes.map(function (p) { return '<option value="' + p.id + '">' + escapeHtml(p.name) + '</option>'; }).join('')
                      : '<option value="">No pipelines — create one first</option>') +
      '</select></div>' +
      '<div class="form-group"><label>Target stage</label><select id="thStage"><option value="">Select a pipeline first</option></select></div>' +
      '<div class="form-group"><label>Min score</label><input type="number" id="thMin" value="0"></div>' +
      '<div class="form-group"><label>Max score</label><input type="number" id="thMax" value="100"></div>' +
      '<div class="form-group"><label>Action</label><select id="thAction">' +
        '<option value="move_stage">Move stage</option><option value="notify">Notify</option>' +
        '<option value="assign">Assign</option></select></div>' +
      '<p class="form-hint">POST /api/scoring/thresholds — a threshold belongs to a pipeline and a target stage (both are required by the API).</p>',
      '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
      '<button class="btn btn-primary" onclick="scCreateThreshold()">Add</button>');
    scLoadStages();
  })();
}
async function scLoadStages() {
  const pid = (document.getElementById('thPipeline') || {}).value;
  const sel = document.getElementById('thStage');
  if (!sel) return;
  sel.innerHTML = '<option value="">Loading…</option>';
  if (!pid) { sel.innerHTML = '<option value="">No pipeline selected</option>'; return; }
  try {
    const stages = famList(await API.get('/pipelines/' + pid + '/stages'), 'stages');
    sel.innerHTML = stages.length
      ? stages.map(function (s) { return '<option value="' + s.id + '">' + escapeHtml(s.name) + '</option>'; }).join('')
      : '<option value="">This pipeline has no stages yet</option>';
  } catch (e) { sel.innerHTML = '<option value="">Could not load stages</option>'; }
}
async function scCreateThreshold() {
  const pipeline_id = (document.getElementById('thPipeline') || {}).value;
  const target_stage_id = (document.getElementById('thStage') || {}).value;
  if (!pipeline_id || !target_stage_id) { toast('Pick a pipeline and a target stage', 'error'); return; }
  try {
    await API.post('/scoring/thresholds', {
      pipeline_id: pipeline_id,
      target_stage_id: target_stage_id,
      min_score: parseInt(document.getElementById('thMin').value, 10) || 0,
      max_score: parseInt(document.getElementById('thMax').value, 10) || 0,
      action: document.getElementById('thAction').value
    });
    closeModal(); toast('Threshold added', 'success'); loadScoringTab();
  } catch (e) { toast('Add failed: ' + e.message, 'error'); }
}
function scDeleteThreshold(id) {
  confirmThen('Delete this scoring threshold? Contacts stop being scored against it.', function () {
    API.del('/scoring/thresholds/' + id)
      .then(function () { toast('Threshold deleted', 'success'); loadScoringTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
function scPickContact() {
  const sel = document.getElementById('scContact');
  return sel ? sel.value : '';
}
async function scLoadContact() {
  const cid = scPickContact(), out = document.getElementById('scContactOut');
  if (!cid) { toast('No contact selected', 'error'); return; }
  SC_CID = cid;
  try {
    const s = await API.get('/scoring/scores/' + cid);
    let why = '<div style="margin-top:10px"><strong>Why:</strong> ' +
      'fit ' + (s.fit_score || 0) + '/30 (' + escapeHtml((s.fit && s.fit.reason) || 'no fit signals yet') + '), ' +
      'engagement ' + (s.engagement_score || 0) + '/70</div>';
    if (s.ready_now) why += '<div style="margin-top:4px"><span class="badge badge-success">ready now</span> Hot for 72 hours from their call, quote request or booking.</div>';
    const rs = s.reasons || [];
    why += rs.length
      ? '<div style="margin-top:8px">' + rs.map(function (x) {
          return '<div style="font-size:.85rem;color:var(--text-secondary)">' + escapeHtml(x.reason || x.event_type) +
            ' <span style="opacity:.6">\u00b7 ' + (x.created_at ? new Date(x.created_at).toLocaleDateString() : '') + '</span></div>';
        }).join('') + '</div>'
      : '<div style="margin-top:8px;color:var(--text-secondary)">Nothing scored yet — a link click, reply, booking or quote request will show up here.</div>';
    out.innerHTML = '<div class="stats-grid"><div class="stat-card accent"><div class="stat-value">' +
      (s.total_score || 0) + '</div><div class="stat-label">Score (0\u2013100)</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + fh(scBandLabel(s.category)) + '</div><div class="stat-label">Band</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + fh(scEventLabel(s.last_event_type || '')) + '</div><div class="stat-label">Last event</div></div></div>' + why;
  } catch (e) {
    out.innerHTML = '<p style="color:var(--text-secondary)">Score for this contact: ' + escapeHtml(e.message) + '</p>';
  }
}
async function scLoadHistory() {
  const cid = scPickContact(), out = document.getElementById('scContactOut');
  if (!cid) { toast('No contact selected', 'error'); return; }
  SC_CID = cid;
  try {
    const hist = famList(await API.get('/scoring/history/' + cid), 'history');
    out.innerHTML = dataTable(['When', 'Event', 'Points', 'Before', 'After', 'Reason'],
      hist.map(function (x) {
        return [x.created_at ? new Date(x.created_at).toLocaleString() : '—', fh(x.event_type),
          x.points, x.previous_score, x.new_score, fh(x.reason)];
      }), 'No score history for this contact yet.');
  } catch (e) { famErr(out, 'Score history', e); }
}
async function scRecalc() {
  const cid = scPickContact();
  if (!cid) { toast('No contact selected', 'error'); return; }
  try {
    await API.post('/scoring/calculate/' + cid, { event_type: document.getElementById('scEvent').value });
    toast('Score recalculated', 'success');
    SC_CID = cid; scLoadContact(); loadScoringTab();
  } catch (e) { toast('Recalculate failed: ' + e.message, 'error'); }
}

// ---------------------------------------------------------------- TAGS
function tagsShell() {
  return pageHeader('Tags', 'Tag categories and tags',
    '<button class="btn btn-secondary btn-sm" onclick="tgNewCategory()">+ New Category</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="tgNewTag()">+ New Tag</button>') +
  '<div id="tagsTable"><div class="loading-wrap"><div class="spinner"></div> Loading tags...</div></div>';
}
function tgNewCategory() {
  showModal('New Tag Category',
    '<div class="form-group"><label>Name</label><input type="text" id="tgCatName"></div>' +
    '<div class="form-group"><label>Colour</label><input type="text" id="tgCatColor" value="#6366f1"></div>' +
    '<div class="form-group"><label style="display:flex;gap:8px;align-items:flex-start">' +
      '<input type="checkbox" id="tgCatExclusive" style="margin-top:3px">' +
      '<span><strong>Only one tag from this category at a time</strong>' +
      '<br><span class="config-desc">For a lead temperature: a contact is Hot <em>or</em> Warm <em>or</em> Cold. ' +
      'When a new one is applied the old one is removed, after the new one is in place, so nobody is ever left ' +
      'with no temperature.</span></span></label></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tgCreateCategory()">Create</button>');
}
async function tgCreateCategory() {
  const name = (document.getElementById('tgCatName').value || '').trim();
  if (!name) { toast('Category name is required', 'error'); return; }
  try {
    const exclusiveEl = document.getElementById('tgCatExclusive');
    await API.post('/v1/tags/categories', { name: name,
      color: (document.getElementById('tgCatColor').value || '').trim() || null,
      is_exclusive: !!(exclusiveEl && exclusiveEl.checked) });
    closeModal(); toast('Category created', 'success'); loadTagsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function tgNewTag() {
  showModal('New Tag',
    '<div class="form-group"><label>Name</label><input type="text" id="tgName"></div>' +
    '<div class="form-group"><label>Colour</label><input type="text" id="tgColor" value="#6B7280"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tgCreateTag()">Create</button>');
}
async function tgCreateTag() {
  const name = (document.getElementById('tgName').value || '').trim();
  if (!name) { toast('Tag name is required', 'error'); return; }
  try {
    await API.post('/v1/tags', { name: name, color: (document.getElementById('tgColor').value || '').trim() || null });
    closeModal(); toast('Tag created', 'success'); loadTagsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}

// ── SCORING WEBHOOKS + ROUND-ROBIN ASSIGNMENT (2026-11-21) ───────────────────────────────────────
// Two more endpoint families with no caller anywhere:
//   GET/POST /api/scoring/webhooks, DELETE /:id  — where a lead's score is delivered
//   POST     /api/round-robin/assign             — actually hand a lead to a teammate
// The Lead Scoring screen showed thresholds and history but never the destinations, and the Round
// Robin screen listed teams that could never be used.
var SCW = { rows: [] };

async function scLoadWebhooks() {
  const el = document.getElementById('scWebhooksWrap');
  if (!el) return;
  let rows = [];
  try { const d = await API.get('/scoring/webhooks'); rows = (d && Array.isArray(d.webhooks)) ? d.webhooks : []; } catch (_) {}
  SCW.rows = rows;
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">Where a lead score is delivered when it changes — your own automation, a Slack hook, an n8n workflow. Leave this empty and scores stay inside CoreSwift.</p>' +
    '<div style="margin-bottom:10px"><button type="button" class="btn btn-primary btn-sm" data-scw-add="1">+ Add an address</button></div>' +
    (rows.length
      ? dataTable(['Name', 'Address', ''], rows.map(function (w) {
          return ['<strong>' + escapeHtml(w.name || '—') + '</strong>', '<code style="word-break:break-all">' + escapeHtml(w.url || '') + '</code>',
                  '<button type="button" class="btn btn-ghost btn-xs" data-scw-del="' + escapeHtmlAttr(String(w.id)) + '">Remove</button>'];
        }), '')
      : '<p style="color:var(--text-secondary);font-size:13px">No destinations yet — a score nobody receives is a number on a screen.</p>');
  el.innerHTML = card('Score destinations', body);
}

function scAddWebhook() {
  showModal('Add a score destination',
    '<div class="form-group"><label>Name</label><input type="text" id="scwName" placeholder="n8n lead router" autofocus></div>' +
    '<div class="form-group"><label>Web address</label><input type="text" id="scwUrl" placeholder="https://…"></div>' +
    // `min_score` is REQUIRED by POST /api/scoring/webhooks (its absence answered 422 "missing field
    // min_score"), so the form asks for it instead of letting the save fail.
    '<div class="form-group"><label>Send when the score is at least</label><input type="number" id="scwMin" value="50" min="0"></div>' +
    '<div class="form-group"><label>Send when the score is at most (optional)</label><input type="number" id="scwMax" placeholder="no limit"></div>' +
    '<div class="form-group"><label>Signing secret (optional)</label><input type="text" id="scwSecret" placeholder="leave empty if the receiver does not check one">' +
      '<p style="color:var(--text-secondary);font-size:12px;margin:4px 0 0">Stored encrypted; it travels as a signature header so the receiver can prove the call came from you.</p></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="scwSave">Add</button>');
  document.getElementById('scwSave').onclick = async function () {
    const name = (document.getElementById('scwName').value || '').trim();
    const url = (document.getElementById('scwUrl').value || '').trim();
    const secret = (document.getElementById('scwSecret').value || '').trim();
    const minRaw = (document.getElementById('scwMin').value || '').trim();
    const maxRaw = (document.getElementById('scwMax').value || '').trim();
    if (!name || !url) { toast('A name and a web address are both needed', 'error'); return; }
    const min_score = minRaw === '' ? 0 : parseInt(minRaw, 10);
    if (!isFinite(min_score) || min_score < 0) { toast('The minimum score has to be a number of 0 or more', 'error'); return; }
    try {
      await API.post('/scoring/webhooks', {
        name: name, url: url, min_score: min_score,
        max_score: maxRaw === '' ? null : parseInt(maxRaw, 10),
        headers: secret ? { 'X-Signature-Secret': secret } : {}
      });
      closeModal(); toast('Destination added', 'success'); scLoadWebhooks();
    } catch (e) { toast('Could not add it: ' + (e.message || e), 'error'); }
  };
}

function scBindOnce() {
  if (window.__scwBound) return;
  window.__scwBound = true;
  document.addEventListener('click', async function (ev) {
    const t = ev.target; if (!t || !t.closest) return;
    if (t.closest('[data-scw-add]')) { ev.preventDefault(); scAddWebhook(); return; }
    const del = t.closest('[data-scw-del]');
    if (del) {
      ev.preventDefault();
      if (!confirmThen('Remove this destination? Scores stop being delivered there.')) return;
      try { await API.del('/scoring/webhooks/' + encodeURIComponent(del.getAttribute('data-scw-del'))); toast('Removed', 'success'); scLoadWebhooks(); }
      catch (e) { toast('Could not remove it: ' + (e.message || e), 'error'); }
    }
  });
}

TAB_RENDERERS['lead-scoring'] = scoringShell;
TAB_RENDERERS['tags'] = tagsShell;
TAB_LOADERS['lead-scoring'] = function () { loadScoringTab(); scLoadWebhooks(); scBindOnce(); };
TAB_LOADERS['tags'] = loadTagsTab;