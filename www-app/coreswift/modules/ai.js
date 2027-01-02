/* CoreSwift console module: ai
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


function icErr(title, msg) {
  // The gate's own sentence is now "... is not available/included on your current plan. Upgrade to
  // access it." (API.call carries it verbatim), so match that shape too — not only the old sentinel.
  const upgrade = /payment required|forbidden|not entitled|not (?:available|included) (?:in|on) your current plan/i.test(msg || '')
    ? ' This module may be switched off on your plan — check <strong>Features &amp; Plans</strong>.'
    : '';
  // A PLAN REFUSAL ALREADY NAMES ITS OWN MODULE. The gate text is the server's own sentence
  // ("AI scoring is not available on your current plan. Upgrade to access it."), so prefixing the
  // same label again stutters the sentence the customer reads — measured 2026-10-16 in Chromium on a
  // Free account: the AI Assistant pane rendered "AI scoring: AI scoring is not available on your
  // current plan. Upgrade to access it." Drop the prefix when the message already opens with it, and
  // keep it for every other caller (a title that says WHAT failed, e.g. "Could not read your domains").
  const m = msg || 'request failed';
  const head = (title && m.toLowerCase().indexOf(String(title).toLowerCase()) === 0)
    ? ''
    : escapeHtml(title) + ': ';
  return '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">' +
    head + escapeHtml(m) + upgrade + '</p></div></div>';
}

// NOTE: showAddUserModal() was removed here — the Users tab is read-only because no platform
// route creates a user inside an arbitrary account, and the modal only faked one.

// ── Email-aware assistant (kanban t_13b99a22) ───────────────────────────────────────────────────
// The old sendChat() appended a canned "Connect an LLM provider in the Integration Center" bubble
// and never called the server — a dead surface pretending to be a chat. It now POSTs
// /ai/assistant, which builds its context from THIS account's stored mail, and prints the server's
// own plain-English sentence when there is no provider key (nothing is sent to a provider in that
// case, so a fake assistant voice would have been a lie).
function aiChatBubble(role, html, muted) {
  var container = document.getElementById('aiChatLog') || document.getElementById('chatMessages');
  if (!container) return;
  var div = document.createElement('div');
  div.className = 'chat-msg ' + (role === 'You' ? 'user' : 'assistant');
  div.style.cssText = 'padding:10px 12px;border-radius:10px;background:' +
    (role === 'You' ? 'rgba(59,130,246,.12)' : 'var(--bg-secondary)') + ';white-space:pre-wrap;line-height:1.45';
  div.innerHTML = '<div class="msg-role" style="font-size:11px;text-transform:uppercase;letter-spacing:.04em;opacity:.6;margin-bottom:4px">' +
    escapeHtml(role) + '</div><div' + (muted ? ' style="color:var(--text-muted)"' : '') + '>' + html + '</div>';
  container.appendChild(div);
  container.scrollTop = container.scrollHeight;
}

async function sendChat() {
  const input = document.getElementById('chatInput');
  const msg = (input ? input.value : '').trim();
  if (!msg) return;
  const sel = document.getElementById('aiChatMsg');
  const messageId = sel && sel.value ? sel.value : undefined;
  const sendBtn = document.getElementById('aiChatSend');
  aiChatBubble('You', escapeHtml(msg));
  if (input) input.value = '';
  if (sendBtn) { sendBtn.disabled = true; sendBtn.textContent = 'Thinking…'; }
  aiChatBubble('AI Assistant', 'Reading your mail…', true);
  const log = document.getElementById('aiChatLog') || document.getElementById('chatMessages');
  const pending = log ? log.lastChild : null;
  try {
    const body = { question: msg };
    if (messageId) {
      body.message_id = messageId;
    } else {
      // WHOLE MAILBOX, NOT JUST THE INBOX (David 2026-12-13). The scope controls say where to look;
      // an empty folder list means every folder, which is the default because a question about an
      // invoice filed in a folder must not be answered with "I only read the inbox".
      const kind = document.getElementById('aiScopeKind');
      const scope = document.getElementById('aiScopeFolder');
      const days = document.getElementById('aiScopeDays');
      body.scope = (kind && kind.value) || 'mail';
      // Folder and date scopes are MAIL ideas; a ticket question ignores them rather than pretending to
      // filter tickets by a mailbox folder.
      if (body.scope !== 'tickets') {
        if (scope && scope.value) body.folders = [scope.value];
        if (days && days.value) body.since_days = parseInt(days.value, 10) || undefined;
      }
      body.limit = 25;
    }
    const d = await API.post('/ai/assistant', body);
    if (pending && pending.parentNode) pending.parentNode.removeChild(pending);
    aiChatBubble('AI Assistant', escapeHtml(d && d.answer ? d.answer : '(no answer)'));
  } catch (e) {
    if (pending && pending.parentNode) pending.parentNode.removeChild(pending);
    // The server's sentence goes on screen verbatim: for a missing key it is the plain "add an AI
    // provider key in Settings" line, and no provider was called to produce it.
    aiChatBubble('AI Assistant', escapeHtml(e && e.message ? e.message : String(e)), true);
  } finally {
    if (sendBtn) { sendBtn.disabled = false; sendBtn.textContent = 'Ask'; }
  }
}

// "Ask AI about this message" from the inbox lands here: preselect the message and focus the box,
// so the question is answered about THAT message's stored text instead of the inbox list.
window.aiAssistantOpen = function (messageId, question) {
  if (typeof switchTab === 'function') switchTab('ai-assistant');
  const sel = document.getElementById('aiChatMsg');
  if (sel && messageId) {
    const found = Array.prototype.some.call(sel.options, function (o) { return o.value === messageId; });
    if (!found) {
      const opt = document.createElement('option');
      opt.value = messageId;
      opt.textContent = 'The message you opened in your inbox';
      sel.appendChild(opt);
    }
    sel.value = messageId;
  }
  const input = document.getElementById('chatInput');
  if (input) { input.value = question || ''; input.focus(); }
};

// "Draft a reply" from the assistant tab: the text is placed in the INBOX reply box, UNSENT. The
// only code that can deliver a reply is the inbox's own Send reply button.
async function aiDraftReply() {
  const sel = document.getElementById('aiChatMsg');
  const id = sel && sel.value ? sel.value : '';
  const note = document.getElementById('aiChatNote');
  if (!id) { if (note) note.textContent = 'Pick a message above first — a reply is written to one message.'; return; }
  if (note) note.textContent = 'Writing a draft…';
  try {
    const d = await API.post('/ai/assistant', {
      message_id: id, mode: 'draft_reply',
      question: 'Write a reply to this message.'
    });
    // THE TOKEN CHECK (kanban t_f88afff0). The draft is written with merge tokens instead of typed
    // names, numbers and links; anything the model typed literally is listed here with the token
    // that would carry it. Nothing is converted automatically — the user edits or leaves it.
    const flags = (d && d.flags) || [];
    const flagText = flags.length
      ? ' Typed instead of a merge field: ' + flags.map(function (f) {
          return (f.kind === 'phone_number' ? 'a phone number' : '"' + (f.text || f.kind) + '"') + ' → ' + f.suggested_token;
        }).join('; ') + '. Open the draft and replace it if you want it to follow your records.'
      : ' Every name, company and link in the draft is a merge field, so it follows your Business Profile.';
    if (typeof window.peOpenMessageWithDraft === 'function') {
      await window.peOpenMessageWithDraft(id, d.answer);
      if (note) note.textContent = 'Draft placed in the reply box. Nothing is sent until you press Send reply.' + flagText;
    } else {
      if (note) note.textContent = d.answer + flagText;
    }
  } catch (e) {
    if (note) note.textContent = e && e.message ? e.message : String(e);
  }
}
// ── Agent ────────────────────────────────────────────────────────────────────────────────────────────────
// Limits, the catalogue of things it may ask for, and everything waiting for a person. Nothing here acts
// on its own: approving is a button a human presses, and a refusal is kept as a record.
function agentShell() {
  return pageHeader('Agent', 'What the agent may do on its own, and what is waiting for you',
    '<button class="btn btn-secondary btn-sm" onclick="agentLoad()">Refresh</button>') +
    '<div id="agentLimits"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '<div id="agentQueue" style="margin-top:16px"></div>' +
    '<div id="agentKinds" style="margin-top:16px"></div>';
}

async function agentLoad() {
  const limitsEl = document.getElementById('agentLimits');
  const queueEl = document.getElementById('agentQueue');
  const kindsEl = document.getElementById('agentKinds');
  if (!limitsEl) return;
  let limits = null, actions = [], kinds = [];
  try {
    const res = await Promise.all([
      API.get('/agent/limits'),
      API.get('/agent/actions'),
      API.get('/agent/kinds')
    ]);
    limits = res[0]; actions = (res[1] && res[1].actions) || []; kinds = (res[2] && res[2].kinds) || [];
  } catch (e) {
    limitsEl.innerHTML = icErr('Could not load the agent', e.message);
    return;
  }
  const money = (c) => '$' + (Number(c || 0) / 100).toFixed(2);
  const on = !!(limits && limits.enabled);
  let h = card('⚖️ What it may do on its own',
    '<p style="color:var(--text-secondary);margin:0 0 10px">The agent is <strong>' + (on ? 'ON' : 'OFF') +
    '</strong> for this account. Anything above either limit waits for you — it is never done quietly.</p>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
      '<label style="font-size:.78rem;color:var(--text-secondary)">Per action<br>' +
        '<input id="agentPerAction" type="number" min="0" step="1" value="' +
          escapeHtmlAttr(String(limits ? limits.per_action_cents : 0)) + '" style="width:130px"></label>' +
      '<label style="font-size:.78rem;color:var(--text-secondary)">Ceiling (cents)<br>' +
        '<input id="agentCeiling" type="number" min="0" step="1" value="' +
          escapeHtmlAttr(String(limits ? limits.ceiling_cents : 0)) + '" style="width:130px"></label>' +
      '<label style="font-size:.78rem;color:var(--text-secondary);display:flex;align-items:center;gap:6px">' +
        '<input id="agentEnabled" type="checkbox"' + (on ? ' checked' : '') + '> Enabled</label>' +
      '<button class="btn btn-primary btn-sm" onclick="agentSaveLimits()">Save</button>' +
    '</div>' +
    '<p style="color:var(--text-muted);font-size:.74rem;margin:10px 0 0">Currently ' + money(limits && limits.per_action_cents) +
      ' per action, ceiling ' + money(limits && limits.ceiling_cents) + '. A per-action limit can never exceed the ceiling.</p>');
  limitsEl.innerHTML = h;

  if (!actions.length) {
    queueEl.innerHTML = card('📋 Nothing waiting', '<p style="color:var(--text-secondary);margin:0">The agent has not asked to do anything.</p>');
  } else {
    let rows = '<div style="overflow:auto"><table class="table"><thead><tr><th>When</th><th>Action</th><th>Status</th><th>Why</th><th></th></tr></thead><tbody>';
    actions.forEach(function (a) {
      var badge = a.status === 'executed' ? 'badge-primary'
        : a.status === 'failed' ? 'badge-danger'
        : a.status === 'refused' ? 'badge-muted' : 'badge-warning';
      var why = a.held_because || a.reason || a.detail || '';
      var buttons = (a.status === 'proposed' || a.status === 'approved')
        ? '<button class="btn btn-primary btn-xs" onclick="agentDecide(\'' + a.id + '\',\'approve\')">Approve</button> ' +
          '<button class="btn btn-secondary btn-xs" onclick="agentDecide(\'' + a.id + '\',\'refuse\')">Refuse</button>'
        : '';
      rows += '<tr><td>' + (a.created_at ? new Date(a.created_at).toLocaleString() : '') + '</td>' +
        '<td>' + escapeHtml(a.kind) + '</td>' +
        '<td><span class="badge ' + badge + '">' + escapeHtml(a.status) + '</span></td>' +
        '<td style="font-size:.78rem;color:var(--text-secondary)">' + escapeHtml(why) + '</td>' +
        '<td>' + buttons + '</td></tr>';
    });
    rows += '</tbody></table></div>';
    queueEl.innerHTML = card('📋 What it asked for', rows);
  }

  if (kinds.length) {
    var body = '<ul style="margin:0;padding-left:18px;color:var(--text-secondary);font-size:.82rem">' +
      kinds.map(function (k) {
        return '<li><strong>' + escapeHtml(k.label) + '</strong> — ' + escapeHtml(k.description) +
          (k.spends ? ' <span class="badge badge-warning">spends money</span>' : '') + '</li>';
      }).join('') + '</ul>';
    kindsEl.innerHTML = card('🧾 What it can ask for', body);
  }
}

async function agentSaveLimits() {
  var body = {
    per_action_cents: parseInt(document.getElementById('agentPerAction').value || '0', 10),
    ceiling_cents: parseInt(document.getElementById('agentCeiling').value || '0', 10),
    enabled: document.getElementById('agentEnabled').checked
  };
  try {
    await API.put('/agent/limits', body);
    toast('Agent limits saved');
    agentLoad();
  } catch (e) { toast('Could not save: ' + e.message, 'error'); }
}

async function agentDecide(id, what) {
  try {
    // Each decision is its own path-shaped literal so the ui-coverage watch reads both doors
    // (approve / refuse) as call sites — the URL used to be built from a variable suffix.
    const url = what === 'approve'
      ? `/agent/actions/${encodeURIComponent(id)}/approve`
      : `/agent/actions/${encodeURIComponent(id)}/refuse`;
    await API.post(url, {});
    toast(what === 'approve' ? 'Approved and carried out' : 'Refused');
    agentLoad();
  } catch (e) { toast('Could not ' + what + ': ' + e.message, 'error'); }
}

TAB_RENDERERS['agent'] = agentShell;
TAB_LOADERS['agent'] = agentLoad; // 2 MB minus the multipart envelope — the SAME cap the server checks

// The caller's OWN account id, read from the signed token's `aid` claim: it is what the server
// authors the write against, so it can never be another account's id and cannot be typed in.
function currentAid() {
  try { return JSON.parse(atob((STATE.token || '').split('.')[1])).aid || ''; } catch (_) { return ''; }
}

// ═══ t_4b6f1a5c residual dead-endpoint wiring ═══
// Every route below was registered by the backend and called by NO shipped surface
// (recount: /opt/swift/docs/evidence/coreswift-dead-endpoint-recount-2026-09-22.md).
// Two nav entries — `ai-assistant` and `bookings` — existed in MENU with NO renderer,
// so they fell through to renderTab's "under development" placeholder: that is where
// the AI scoring module and the booking admin surface were meant to live.
//
// AI:            POST /ai/prioritize, /predict, /recommend, /timing, /risk, /channel, /message
// Delay queue:   GET /events/delayed, DELETE /events/delayed/:id   (writers: src/monitoring/*)
// Private email: PATCH+DELETE /private-email/boxes/:id, /private-email/auto-replies/:id
// Tags:          POST /tags/assign, DELETE /tags/assign/:id, GET /tags/entity/:type/:id
// Bookings:      GET /bookings/calendars, GET+PATCH /bookings/calendars/:slug,
//                GET /bookings/calendars/:slug/slots, PATCH /bookings/calendars/:slug/slots/:id,
//                GET /bookings/bookings, POST /bookings/bookings/:id/cancel
// The AI module is a PLAN module (module_registry key `ai_enabled`): when the tenant's
// plan does not carry it the API answers 402 and this panel says so instead of
// rendering an empty table.

// ── AI Assistant ────────────────────────────────────────────────────────────
function aiShell() {
  return pageHeader('AI Assistant', 'Ask about your own mail, draft a reply, and rank who to call first',
    '<button class="btn btn-secondary btn-sm" id="aiRefresh">↻ Re-score contacts</button>') +
    // The email-aware assistant (kanban t_13b99a22). It replaced a chat box that only ever printed
    // "connect an LLM provider" without asking the server anything.
    card('💬 Ask about your mail',
      '<p style="color:var(--text-secondary);margin:0 0 10px">The assistant reads only the mail stored in this account — the message you pick below, or the ten newest inbox messages. It is told to say plainly when an answer is not in the messages rather than guess, and it never sends mail: a drafted reply is placed in your reply box for you to send.</p>' +
      '<div id="aiKeyLine" style="margin-bottom:10px;font-size:13px;color:var(--text-secondary)"></div>' +
      '<div id="aiChatLog" style="max-height:320px;overflow:auto;display:flex;flex-direction:column;gap:8px;padding:2px"></div>' +
      '<div style="display:flex;gap:8px;margin-top:10px;flex-wrap:wrap">' +
        '<select id="aiChatMsg" style="max-width:320px;padding:8px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary);font:inherit">' +
          '<option value="">The whole mailbox (search every folder)</option>' +
        '</select>' +
        '<input type="text" id="chatInput" placeholder="e.g. Did anyone ask for a refund this week?"' +
          ' style="flex:1;min-width:220px;padding:9px 12px;border:1px solid var(--border);border-radius:9px;font:inherit"' +
          ' onkeydown="if(event.key===&#39;Enter&#39;){sendChat()}">' +
        '<button class="btn btn-primary" id="aiChatSend" onclick="sendChat()">Ask</button>' +
      '</div>' +
      // WHERE TO LOOK: the whole mailbox by default, one folder on request, and a window of time.
      // These are sent with the question, so "search everything" is what actually happens rather
      // than a promise printed under a box that only ever read the ten newest inbox messages.
      '<div style="margin-top:8px;display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
        '<label style="font-size:13px;color:var(--text-secondary)">Ask about</label>' +
        '<select id="aiScopeKind" style="padding:7px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)">' +
          '<option value="mail" selected>Mail</option>' +
          '<option value="tickets">Tickets</option>' +
          '<option value="all">Mail and tickets</option>' +
        '</select>' +
        '<label style="font-size:13px;color:var(--text-secondary)">Look in</label>' +
        '<select id="aiScopeFolder" style="padding:7px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary);max-width:220px">' +
          '<option value="">Every folder</option>' +
        '</select>' +
        '<select id="aiScopeDays" style="padding:7px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)">' +
          '<option value="">Newest matches, any date</option>' +
          '<option value="7">Last 7 days</option>' +
          '<option value="30" selected>Last 30 days</option>' +
          '<option value="90">Last 90 days</option>' +
          '<option value="365">Last year</option>' +
        '</select>' +
        '<button class="btn btn-secondary btn-sm" onclick="aiOpenCommandSheet()">📖 What can I ask?</button>' +
      '</div>' +
      '<div style="margin-top:8px;display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
        '<button class="btn btn-secondary btn-sm" onclick="aiDraftReply()">✍ Draft a reply to the selected message</button>' +
        '<span id="aiChatNote" style="font-size:13px;color:var(--text-secondary)"></span>' +
      '</div>', '') +
    // ONE INSTRUCTION, SEVERAL ACTIONS (roadmap idea 2). Preview writes nothing: it stores a checked
    // plan on the server and shows it. Confirm runs THAT plan once — the browser never sends the steps
    // back, so a tampered page cannot change what gets written. No step here can send mail.
    card('⚡ Do several things at once',
      '<p style="color:var(--text-secondary);margin:0 0 10px">Pick a message, say what you want done, and the assistant writes a plan first. Nothing is changed until you press Confirm.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
        '<select id="aiActionMsg" style="max-width:320px;padding:8px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)">' +
          '<option value="">Pick the message…</option>' +
        '</select>' +
        '<input type="text" id="aiActionInstruction" placeholder="e.g. file this in Invoices, open a ticket and assign it to Sam"' +
          ' style="flex:1;min-width:260px;padding:9px 12px;border:1px solid var(--border);border-radius:9px;font:inherit"' +
          ' onkeydown="if(event.key===&#39;Enter&#39;){aiPreviewActions()}">' +
        '<button class="btn btn-primary" id="aiActionPreview" onclick="aiPreviewActions()">Preview plan</button>' +
      '</div>' +
      '<div id="aiActionPlan" style="margin-top:10px"></div>' +
      '<div id="aiActionNote" style="margin-top:8px;font-size:13px;color:var(--text-secondary)"></div>', '') +
    // WHAT STILL NEEDS A REPLY (roadmap idea 3): the unanswered threads, measured from stored mail.
    '<div id="aiNeedsReply"></div>' +
    '<div id="aiBody"><div class="loading-wrap"><div class="spinner"></div> Scoring your contacts...</div></div>' +
    '<div id="aiResult"></div>' +
    '<br><div id="aiRecommend"></div>';
}

// Fill the assistant's message picker and state its key position BEFORE the owner asks a question:
// an account with no AI provider key is told so in words, instead of typing into a box that would
// only refuse (and NO provider is called to say it).
async function loadAiChatPanel() {
  aiLoadScopes();
  loadNeedsReply();
  try {
    const d = await API.get('/private-email/messages?folder=inbox&limit=20');
    const sel = document.getElementById('aiChatMsg');
    const rows = (d && d.messages) || [];
    if (sel && rows.length) {
      const keep = sel.value;
      sel.innerHTML = '<option value="">The whole mailbox (search every folder)</option>' +
        rows.map(function (m) {
          const label = (m.subject || '(no subject)') + ' — ' + (m.from_name || m.from_address || 'unknown sender');
          return '<option value="' + String(m.id).replace(/"/g, '&quot;') + '">' + escapeHtml(label) + '</option>';
        }).join('');
      if (keep) sel.value = keep;
    }
  } catch (_) { /* the picker simply keeps "whole inbox"; the chat still works */ }
  try {
    const u = await API.get('/ai/usage');
    const line = document.getElementById('aiKeyLine');
    if (line) {
      if (u && u.ai_running === false) {
        line.innerHTML = '⚠ ' + escapeHtml('AI features need an AI provider key on this account. Add one in Settings, then this will work.');
      } else if (u && u.has_own_key === false) {
        line.textContent = 'Running on the platform\'s AI key. Add your own key in Settings to run on yours.';
      }
    }
  } catch (_) {}
}

async function loadAiTab() {
  const el = document.getElementById('aiBody');
  if (!el) return;
  // The mail panel loads independently: scoring sits behind the plan module, and a plan without it
  // must not take the mail assistant down with it (and vice versa).
  loadAiChatPanel();
  const btn = document.getElementById('aiRefresh');
  if (btn) btn.onclick = function () { loadAiTab(); };
  let d;
  try {
    d = await API.post('/ai/prioritize', { limit: 25 });
  } catch (e) {
    // The plan refusal is shown EXACTLY as the server words it — the same plain sentence every
    // sibling panel prints ("AI scoring is not available on your current plan. Upgrade to access
    // it."). Before this the panel substituted its own sentence naming the internal PLAN MODULE KEY
    // (`ai_enabled`) and blaming "the platform admin", which leaked an internal identifier to the
    // customer and hid the upgrade path the plan actually provides (Pro and above carry the module,
    // measured in the live `plan_modules` rows 2026-10-14).
    el.innerHTML = icErr('AI scoring',
      (e && e.planGate)
        ? planGateText(e)
        : e.message);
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
    '<p style="color:var(--text-secondary);margin:0">Ranked by the AI scoring module: score, account health and inactivity. ' +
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

// ── Whole-mailbox scopes, multi-action plans and the needs-a-reply digest (2026-12-13) ──────────
// Three surfaces, one idea: the mail the account already stores is worth more than a list of the
// newest ten. Every call here goes to a route that reads THIS account's rows only.

// The folder picker is filled from the mailboxes' own folder list, so "Look in Invoices" is a folder
// that exists. A failure here leaves "Every folder" alone — the assistant still works.
window.aiLoadScopes = async function () {
  try {
    const d = await API.get('/private-email/folders');
    const rows = (d && (d.folders || d)) || [];
    const sel = document.getElementById('aiScopeFolder');
    const act = document.getElementById('aiActionMsg');
    if (sel) {
      const keep = sel.value;
      sel.innerHTML = '<option value="">Every folder</option>' +
        rows.map(function (f) {
          const name = f.path || f.name || '';
          if (!name || name.indexOf('inbox/') === 0) {
            // A child folder is offered by its path so the server's folder filter matches exactly.
            return '<option value="' + escapeHtml(name) + '">' + escapeHtml(name) + '</option>';
          }
          return '<option value="' + escapeHtml(name) + '">' + escapeHtml(name) + '</option>';
        }).join('');
      if (keep) sel.value = keep;
    }
  } catch (_) { /* keep "Every folder" */ }
  try {
    const d = await API.get('/private-email/messages?folder=inbox&limit=30');
    const rows = (d && d.messages) || [];
    const act = document.getElementById('aiActionMsg');
    if (act) {
      const keep = act.value;
      act.innerHTML = '<option value="">Pick the message…</option>' +
        rows.map(function (m) {
          const label = (m.subject || '(no subject)') + ' — ' + (m.from_name || m.from_address || 'unknown sender');
          return '<option value="' + String(m.id).replace(/"/g, '&quot;') + '">' + escapeHtml(label) + '</option>';
        }).join('');
      if (keep) act.value = keep;
    }
  } catch (_) {}
};

// PREVIEW: ask the server for a plan. Nothing is written by this call.
window.aiPreviewActions = async function () {
  const sel = document.getElementById('aiActionMsg');
  const box = document.getElementById('aiActionInstruction');
  const out = document.getElementById('aiActionPlan');
  const note = document.getElementById('aiActionNote');
  const btn = document.getElementById('aiActionPreview');
  const id = sel && sel.value ? sel.value : '';
  const instruction = box ? box.value.trim() : '';
  if (!id) { if (note) note.textContent = 'Pick the message these actions apply to first.'; return; }
  if (!instruction) { if (note) note.textContent = 'Say what you want done — for example "file this in Invoices and open a ticket".'; return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Planning…'; }
  if (note) note.textContent = 'Working out a plan…';
  if (out) out.innerHTML = '';
  try {
    const d = await API.post('/ai/actions/preview', { message_id: id, instruction: instruction });
    const steps = (d && d.steps) || [];
    const refused = (d && d.refused) || [];
    if (out) {
      out.innerHTML = '<div style="border:1px solid var(--border);border-radius:10px;padding:12px">' +
        '<div style="font-weight:600;margin-bottom:8px">This plan will:</div>' +
        steps.map(function (s, i) {
          return '<div style="display:flex;gap:8px;margin-bottom:6px"><span style="opacity:.6">' + (i + 1) + '.</span><span>' +
            escapeHtml(s.says || s.op) + '</span></div>';
        }).join('') +
        (refused.length
          ? '<div style="margin-top:10px;padding:10px;border-radius:8px;background:rgba(245,158,11,.12)">' +
            '<div style="font-weight:600;margin-bottom:4px">Left out of the plan:</div>' +
            refused.map(function (r) { return '<div style="font-size:13px">• ' + escapeHtml(r.reason || 'not supported') + '</div>'; }).join('') +
            '</div>'
          : '') +
        '<div style="margin-top:12px;display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
          '<button class="btn btn-primary btn-sm" onclick="aiApplyActions(\'' + String(d.plan_id) + '\')">Confirm — run this plan</button>' +
          '<button class="btn btn-secondary btn-sm" onclick="document.getElementById(\'aiActionPlan\').innerHTML=\'\'">Cancel</button>' +
          '<span style="font-size:13px;color:var(--text-secondary)">Nothing has been changed yet.</span>' +
        '</div>' +
      '</div>';
    }
    if (note) note.textContent = '';
  } catch (e) {
    if (note) note.textContent = fail(e);
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Preview plan'; }
  }
};

// CONFIRM: run the stored plan by id. The steps are NOT sent from here — the server runs the plan it
// wrote, which is what makes a tampered page harmless. Pressing twice is a no-op, not a second ticket.
window.aiApplyActions = async function (planId) {
  const out = document.getElementById('aiActionPlan');
  const note = document.getElementById('aiActionNote');
  if (note) note.textContent = 'Running the plan…';
  try {
    const d = await API.post('/ai/actions/apply', { plan_id: planId });
    const done = (d && d.applied) || [];
    const failed = (d && d.failed) || [];
    if (out) {
      out.innerHTML = '<div style="border:1px solid var(--border);border-radius:10px;padding:12px">' +
        '<div style="font-weight:600;margin-bottom:8px">' + escapeHtml((d && d.message) || 'Done.') + '</div>' +
        done.map(function (s) { return '<div style="font-size:13px">✓ ' + escapeHtml(s.op) + (s.folder ? ' → ' + escapeHtml(s.folder) : '') + (s.ticket_id ? ' (ticket opened)' : '') + '</div>'; }).join('') +
        failed.map(function (s) { return '<div style="font-size:13px;color:#f59e0b">• ' + escapeHtml(s.op) + ': ' + escapeHtml(s.error) + '</div>'; }).join('') +
      '</div>';
    }
    if (note) note.textContent = '';
    // The inbox and the folder list both changed; repaint them so the screen matches the rows.
    if (typeof window.peReload === 'function') { try { window.peReload(); } catch (_) {} }
    aiLoadScopes();
    loadNeedsReply();
  } catch (e) {
    if (note) note.textContent = fail(e);
  }
};

// WHAT STILL NEEDS A REPLY: inbound mail nobody has answered, grouped by the person waiting.
window.loadNeedsReply = async function () {
  const host = document.getElementById('aiNeedsReply');
  if (!host) return;
  let d;
  try {
    d = await API.get('/mail/needs-reply?days=7');
  } catch (e) {
    host.innerHTML = '';
    return;
  }
  const threads = (d && d.threads) || [];
  const count = (d && d.waiting_messages) || 0;
  host.innerHTML = card('⏳ Waiting for a reply',
    (count === 0
      ? '<p style="margin:0;color:var(--text-secondary)">' + escapeHtml((d && d.empty_means) || 'Nobody is waiting on a reply this week.') + '</p>'
      : '<p style="margin:0 0 10px;color:var(--text-secondary)">' + count + ' message(s) from ' + threads.length +
        ' sender(s) in the last 7 days have no reply from this mailbox.</p>' +
        '<table class="data-table"><thead><tr><th>Who is waiting</th><th>Messages</th><th>Oldest waiting</th><th>What about</th></tr></thead><tbody>' +
        threads.map(function (t) {
          return '<tr><td>' + escapeHtml(t.from_name || t.from_address) + '</td>' +
            '<td>' + (t.waiting_messages || 0) + '</td>' +
            '<td>' + escapeHtml(String(t.last_waiting || '').slice(0, 16).replace('T', ' ')) + '</td>' +
            '<td>' + escapeHtml((t.subjects || []).join(' · ')) + '</td></tr>';
        }).join('') +
        '</tbody></table>') +
    '<div style="margin-top:8px;font-size:12px;color:var(--text-muted)">' + escapeHtml((d && d.how_this_is_measured) || '') + '</div>', '');
};

// The command sheet, served next to the console so it can be read without a login.
window.aiOpenCommandSheet = function () {
  window.open('/help/assistant-commands.html', '_blank');
};

// ── registrations (MENU already carries `ai-assistant` and `bookings`) ──────
TAB_RENDERERS['ai-assistant'] = aiShell;
TAB_LOADERS['ai-assistant'] = loadAiTab;