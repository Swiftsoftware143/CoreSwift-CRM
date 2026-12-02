/* CoreSwift ADMIN console module: ai-assistant
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

// NOTE: showAddUserModal() was removed — it closed the modal and toasted "User added" while issuing
// NO request, so the operator was told a user existed while nothing was created. There is no platform
// route that creates a user inside an arbitrary workspace (GET /api/admin/users lists; nothing POSTs),
// so the Users tab is read-only. The identical control was already removed from the tenant console
// (nginx/www-app/coreswift/index.html). Creating a user here needs a real route first (or an invite
// flow) — a product decision, not a UI stub.

// ── AI Assistant (real backend: /api/ai/*, same routes the tenant console drives) ──────
function aiShell() {
  return pageHeader('AI Assistant', 'Who to call first, and what to say — computed from this workspace',
    '<button class="btn btn-secondary btn-sm" id="aiRefresh">↻ Re-score contacts</button>') +
    '<div id="aiUsage" style="color:var(--text-secondary);font-size:.85rem;margin:0 0 10px"></div>' +
    '<div id="aiBody"><div class="loading-wrap"><div class="spinner"></div> Scoring your contacts...</div></div>' +
    '<div id="aiResult"></div>' +
    '<br><div id="aiRecommend"></div>';
}

async function loadAiTab() {
  const el = document.getElementById('aiBody');
  if (!el) return;
  const btn = document.getElementById('aiRefresh');
  if (btn) btn.onclick = function () { loadAiTab(); };

  // Provider status FIRST, so the panel states the truth about AI-written copy instead of the
  // fake chat's canned "connect a provider" sentence. A failed read paints nothing: silence is
  // honest, a guess is not.
  try {
    const usage = await API.get('/ai/usage');
    const u = document.getElementById('aiUsage');
    if (u && usage) {
      u.textContent = (usage.has_own_key || usage.platform_key_available)
        ? 'AI-written copy is on — this workspace has a provider key connected.'
        : 'No provider key is connected, so Draft uses the built-in template (real copy you can edit). Connect OpenAI, DeepSeek or Anthropic under Integrations for AI-written copy.';
    }
  } catch (_) { /* the status line is a nicety; the panel below is the product */ }

  let d;
  try {
    d = await API.post('/ai/prioritize', { limit: 25 });
  } catch (e) {
    // The plan refusal is shown EXACTLY as the server words it, and never as an internal key.
    el.innerHTML = icErr('AI scoring', (e && e.planGate) ? planGateText(e) : e.message);
    const rec = document.getElementById('aiRecommend');
    if (rec) rec.innerHTML = '';
    return;
  }
  const rows = ((d && d.prioritized) || []).map(function (c) {
    const id = escapeHtmlAttr(c.contact_id);
    return [
      escapeHtml(c.name || '—'),
      escapeHtml(c.email || '—'),
      '<strong>' + (c.priority_score == null ? '—' : c.priority_score) + '</strong>',
      escapeHtml(c.risk_level || 'healthy'),
      c.days_inactive == null ? '—' : c.days_inactive + 'd',
      escapeHtml(c.recommended_action || '—'),
      '<button class="btn btn-ghost btn-xs" onclick="aiRun(\'risk\',\'' + id + '\')">Risk</button>' +
      ' <button class="btn btn-ghost btn-xs" onclick="aiRun(\'predict\',\'' + id + '\')">Win %</button>' +
      ' <button class="btn btn-ghost btn-xs" onclick="aiRun(\'timing\',\'' + id + '\')">Timing</button>' +
      ' <button class="btn btn-ghost btn-xs" onclick="aiRun(\'channel\',\'' + id + '\')">Channel</button>' +
      ' <button class="btn btn-ghost btn-xs" onclick="aiRun(\'message\',\'' + id + '\')">Draft</button>'
    ];
  });
  el.innerHTML = card('Priority queue (' + rows.length + ' of ' + ((d && d.count) || 0) + ')',
    '<p style="color:var(--text-secondary);margin:0">Ranked by the AI scoring module: lead score, account health and inactivity. ' +
    'Pick an action on a row to ask the assistant about that contact.</p>' +
    dataTable(['Contact', 'Email', 'Priority', 'Risk', 'Inactive', 'Recommended', 'Ask the assistant'],
      rows, 'No contacts to score yet.'), '');

  const rec2 = document.getElementById('aiRecommend');
  if (rec2) {
    rec2.innerHTML = card('🎯 Recommend a campaign',
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:240px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Goal</label>' +
        '<input type="text" id="aiGoal" placeholder="re-engage trial users who never imported contacts"></div>' +
        '<button class="btn btn-primary btn-sm" id="aiGoalGo">Recommend</button>' +
      '</div>', '');
    const g = document.getElementById('aiGoalGo');
    if (g) g.addEventListener('click', aiRecommend);
  }
}

async function aiRun(action, contactId) {
  const out = document.getElementById('aiResult');
  if (out) out.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Asking the assistant...</div>';
  let d;
  try {
    if (action === 'risk') d = await API.post('/ai/risk', { contact_id: contactId });
    else if (action === 'predict') d = await API.post('/ai/predict', { contact_id: contactId });
    else if (action === 'timing') d = await API.post('/ai/timing', { contact_id: contactId });
    else if (action === 'channel') d = await API.post('/ai/channel', { contact_id: contactId, context: 'churn_risk' });
    else d = await API.post('/ai/message', { contact_id: contactId, context: 'churn_risk', channel: 'email' });
  } catch (e) {
    if (out) out.innerHTML = icErr('The assistant could not answer', e.message);
    return;
  }
  aiShow(action, d);
}

async function aiRecommend() {
  const goalEl = document.getElementById('aiGoal');
  const goal = goalEl ? String(goalEl.value || '').trim() : '';
  if (!goal) { toast('Type a goal first', 'error'); return; }
  const out = document.getElementById('aiResult');
  if (out) out.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Building a recommendation...</div>';
  let d;
  try { d = await API.post('/ai/recommend', { campaign_goal: goal }); }
  catch (e) { if (out) out.innerHTML = icErr('The assistant could not answer', e.message); return; }
  aiShow('recommend', d);
}

function aiShow(action, d) {
  const out = document.getElementById('aiResult');
  if (!out) return;
  const titles = { risk: '🛑 Churn risk', predict: '📈 Win probability', timing: '⏰ Best send time',
                   channel: '📣 Suggested channel', message: '✍️ Drafted follow-up',
                   recommend: '🎯 Campaign recommendation' };
  // The answer is written as SENTENCES for the person reading it (2026-11-29). This used to print
  // the route's JSON verbatim, so an operator was handed `{"churn_probability":0.37,...}` instead of
  // "37% chance they cancel". The raw answer stays one click away under the panel, for support.
  let body = aiSentences(action, d);
  if (d && d.subject && d.body) {
    body = '<div class="form-group"><label>Subject</label><input type="text" readonly value="' +
      escapeHtmlAttr(d.subject) + '"></div>' +
      '<div class="form-group"><label>Body</label><textarea rows="8" readonly>' + escapeHtml(d.body) + '</textarea></div>' +
      '<p style="color:var(--text-secondary)">Saved to Email Templates as <code>' + escapeHtml(d.template_slug || '') + '</code>, ' +
      'ready to send from there.</p>';
  }
  const raw = '<details style="margin-top:10px"><summary style="cursor:pointer;color:var(--text-secondary);font-size:.8rem">Show the raw answer</summary>' +
    '<pre style="white-space:pre-wrap;word-break:break-word;font-size:.78rem;margin:6px 0 0">' +
    escapeHtml(JSON.stringify(d, null, 1)) + '</pre></details>';
  out.innerHTML = card(titles[action] || action, body + raw, '');
}

function aiPct(v) {
  if (v == null || isNaN(Number(v))) return 'unknown';
  return Math.round(Number(v) * 100) + '%';
}

function aiSentences(action, d) {
  d = d || {};
  const p = function (t) { return '<p style="margin:0 0 8px">' + t + '</p>'; };
  const num = function (v, suffix) { return v == null ? 'unknown' : escapeHtml(String(v)) + (suffix || ''); };
  if (action === 'risk') {
    return p('<strong>Risk: ' + escapeHtml(d.risk_tier || 'unknown') + '</strong> — about ' + aiPct(d.churn_probability) + ' chance they cancel.') +
      p('The account is ' + num(d.age_days, ' days') + ' old, idle for ' + num(d.inactivity_days, ' days') +
        ', with ' + num(d.signals_count == null ? 0 : d.signals_count) + ' warning signals.') +
      p('<strong>What to do:</strong> ' + escapeHtml(d.intervention || d.priority || 'nothing yet'));
  }
  if (action === 'predict') {
    const ks = d.key_signals || {};
    return p('<strong>Win probability: ' + aiPct(d.win_probability) + '</strong>') +
      p('Signals seen: ' + num(ks.positive_signals == null ? 0 : ks.positive_signals) + ' positive, ' +
        num(ks.negative_signals == null ? 0 : ks.negative_signals) + ' negative.') +
      p('<strong>Suggested move:</strong> ' + escapeHtml(d.recommendation || 'keep working the deal'));
  }
  if (action === 'timing') {
    const h = d.recommended_hour;
    return p('<strong>Best time: ' + escapeHtml(d.recommended_day || 'a weekday') + ', around ' +
        escapeHtml(h == null ? 'unknown' : String(h) + ':00') + ' (' + escapeHtml(d.best_window || '') + ')</strong>') +
      p('Why: ' + escapeHtml(d.reason || 'not enough data yet')) +
      p('Confidence: ' + aiPct(d.confidence));
  }
  if (action === 'channel') {
    return p('<strong>Use ' + escapeHtml(d.recommended_channel || 'email') + '</strong> (confidence ' + aiPct(d.confidence) + ')') +
      p('Why: ' + escapeHtml(d.reason || 'not enough data yet'));
  }
  if (action === 'recommend') {
    let s = p('<strong>' + escapeHtml(d.ai_message || 'Recommendation ready.') + '</strong>');
    if (d.recommended_template) {
      s += p('Template to use: <code>' + escapeHtml(d.recommended_template) + '</code>');
    }
    const segs = d.segments || [];
    if (segs.length) {
      s += '<div class="table-wrap"><table><thead><tr><th>Segment</th><th>Contacts</th><th>Average health</th><th>Offer</th></tr></thead><tbody>' +
        segs.map(function (x) {
          return '<tr><td>' + escapeHtml(x.name || '—') + '</td><td>' + num(x.count == null ? 0 : x.count) +
            '</td><td>' + num(x.avg_health_score == null ? '—' : Math.round(Number(x.avg_health_score))) +
            '</td><td>' + escapeHtml(x.recommended_offer || '—') + '</td></tr>';
        }).join('') + '</tbody></table></div>';
    }
    return s;
  }
  return p('The assistant answered; open the raw answer below for the details.');
}
TAB_RENDERERS['ai-assistant'] = () => aiShell();
