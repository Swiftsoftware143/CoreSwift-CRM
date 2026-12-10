/* CoreSwift console module: ai-settings
 *
 * Settings -> AI (kanban t_252d5e94). David, 2026-12-08: "give them multiple options not just
 * Claude but deep seek Kimi, Gemini pretty much all the major ones."
 *
 * The provider LIST is the server's registry (GET /ai/providers) — this file never hardcodes a
 * provider name, an endpoint or a model. It paints the dropdown, the model field, the key field
 * (write-only; the server answers a mask and never the key), the base URL for a custom endpoint,
 * a Test button that makes ONE real call, and the usage line.
 *
 * A provider the workspace may not use (the owner's Claude subscription, for a customer workspace)
 * is still LISTED, disabled, with the server's own sentence — a control that is merely hidden reads
 * as a bug, and a sentence tells the customer what to do instead.
 */

var AI_SET = { items: [], chosen: null, owner: false, usage: null, pick: null, busy: false };

function aiSetErr(title, msg) {
  return '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">' +
    escapeHtml(title) + ': ' + escapeHtml(msg || 'request failed') + '</p></div></div>';
}

function aiSetShell() {
  return pageHeader('AI', 'Choose which AI provider answers for this workspace — your own key, your own model') +
    '<div id="aiSetWrap" data-ops="ai-settings"><div class="loading-wrap"><div class="spinner"></div> Loading AI providers...</div></div>';
}

async function aiSetLoad() {
  const wrap = document.getElementById('aiSetWrap');
  if (!wrap) return;
  try {
    const res = await Promise.all([
      API.get('/ai/providers'),
      API.get('/ai/usage').catch(function () { return null; })
    ]);
    const prov = res[0] || {};
    AI_SET.items = prov.items || [];
    AI_SET.chosen = prov.chosen || null;
    AI_SET.owner = !!prov.owner_workspace;
    AI_SET.usage = res[1] || null;
    // Pick the workspace's own choice, else the first one it can actually use.
    const chosenItem = AI_SET.items.filter(function (i) { return i.chosen; })[0];
    const usable = AI_SET.items.filter(function (i) { return i.selectable; })[0];
    AI_SET.pick = (chosenItem || usable || AI_SET.items[0] || {}).key || null;
    aiSetRender();
  } catch (e) {
    wrap.innerHTML = aiSetErr('Could not read the AI providers', e.message);
  }
}

function aiSetUsageHtml() {
  const u = AI_SET.usage;
  if (!u) return '';
  const days = escapeHtml(String(u.window_days || 30));
  const rows = u.providers || [];
  if (!rows.length) {
    return card('📈 Usage',
      '<p style="color:var(--text-secondary);margin:0">No model calls in the last ' + days +
      ' days. ' + (u.ai_running
        ? 'Send an email summary or ask the AI Assistant to see it here.'
        : 'No provider is connected yet, so every AI feature is switched off rather than silently doing nothing.') +
      '</p>');
  }
  let total = 0, tokens = 0, platform = 0;
  rows.forEach(function (r) {
    total += (r.calls || 0);
    tokens += (r.tokens_in || 0) + (r.tokens_out || 0);
    platform += (r.calls_on_platform_key || 0);
  });
  let body = '<p style="color:var(--text-secondary);margin:0 0 8px">Last ' + days + ' days on this account: <strong>' +
    escapeHtml(String(total)) + '</strong> call(s), <strong>' + escapeHtml(String(tokens)) + '</strong> tokens' +
    (platform ? ', of which <strong>' + escapeHtml(String(platform)) + '</strong> ran on the platform\'s own key' : '') +
    '.</p><div style="display:grid;gap:4px">';
  rows.forEach(function (r) {
    body += '<div style="display:flex;justify-content:space-between;gap:10px;font-size:.8rem">' +
      '<span>' + escapeHtml(r.provider) + '</span><span style="color:var(--text-secondary)">' +
      escapeHtml(String(r.calls)) + ' call(s) · ' +
      escapeHtml(String((r.tokens_in || 0) + (r.tokens_out || 0))) + ' tokens' +
      (r.calls_on_platform_key ? ' · ' + escapeHtml(String(r.calls_on_platform_key)) + ' on the platform key' : '') +
      '</span></div>';
  });
  body += '</div>';
  return card('📈 Usage', body);
}

function aiSetRender() {
  const wrap = document.getElementById('aiSetWrap');
  if (!wrap) return;

  const opts = AI_SET.items.map(function (i) {
    let tag = '';
    if (!i.selectable) tag = ' — ' + (i.refused_reason || 'not available here');
    else if (i.key_set) tag = ' — key saved';
    else if (i.on_platform_key) tag = ' — runs on the platform key';
    return '<option value="' + escapeHtmlAttr(i.key) + '"' +
      (i.key === AI_SET.pick ? ' selected' : '') +
      (i.selectable ? '' : ' disabled') + '>' + escapeHtml(i.label + tag) + '</option>';
  }).join('');

  wrap.innerHTML =
    card('🔌 Which AI provider answers',
      '<p style="color:var(--text-secondary);margin:0 0 12px">Every AI feature in this workspace — the email assistant, ' +
      'message drafting, summaries and scoring — calls the provider you choose here. Your key is stored ' +
      'sealed against this account and is never shown back in full.</p>' +
      '<div class="form-group"><label for="aiSetProviderSel">Provider</label>' +
      '<select id="aiSetProviderSel" data-ops="ai-provider-select" onchange="aiSetPick(this.value)">' + opts + '</select></div>' +
      '<div id="aiSetFields"></div>') +
    aiSetUsageHtml();

  aiSetFields();
}

function aiSetPick(key) {
  AI_SET.pick = key;
  aiSetFields();
}

function aiSetFields() {
  const el = document.getElementById('aiSetFields');
  if (!el) return;
  const item = AI_SET.items.filter(function (i) { return i.key === AI_SET.pick; })[0];
  if (!item) { el.innerHTML = ''; return; }

  if (!item.selectable) {
    el.innerHTML = '<p style="color:var(--warning,#f59e0b);margin:0">' + escapeHtml(item.refused_reason || 'This provider is not available on this workspace.') + '</p>';
    return;
  }

  const listId = 'aiModelList_' + item.key;
  const datalist = '<datalist id="' + escapeHtmlAttr(listId) + '">' +
    (item.models || []).map(function (m) { return '<option value="' + escapeHtmlAttr(m) + '"></option>'; }).join('') +
    '</datalist>';

  let html = '';
  if (item.note) {
    html += '<p class="form-hint" style="margin:0 0 10px">' + escapeHtml(item.note) + '</p>';
  }
  html += '<div class="form-group"><label for="aiSetModel">Model</label>' +
    '<input type="text" id="aiSetModel" list="' + escapeHtmlAttr(listId) + '" value="' +
    escapeHtmlAttr(item.model || item.model_default || '') + '" placeholder="' +
    escapeHtmlAttr(item.model_default || 'model name') + '">' + datalist +
    '<p class="form-hint">Leave as-is for the provider\'s default (' + escapeHtml(item.model_default || 'none') + ').</p></div>';

  if (item.base_url_editable) {
    html += '<div class="form-group"><label for="aiSetBaseUrl">Base URL</label>' +
      '<input type="text" id="aiSetBaseUrl" value="' + escapeHtmlAttr(item.workspace_base_url || '') +
      '" placeholder="https://ai.example.com/v1">' +
      '<p class="form-hint">The address of an OpenAI-compatible server — your own llama.cpp, Ollama or vLLM host. It must be reachable from the internet over https: the app will not call an address inside its own network.</p></div>';
  }

  if (item.key_required) {
    html += '<div class="form-group"><label for="aiSetKey">API key</label>' +
      '<input type="password" id="aiSetKey" autocomplete="off" value="" placeholder="' +
      escapeHtmlAttr(item.key_set ? 'Saved (' + item.key_masked + ') — leave blank to keep it' : 'Paste your ' + item.label + ' key') + '">' +
      '<p class="form-hint">Write-only: this form shows a saved key as ' +
      (item.key_set ? escapeHtml(item.key_masked) : 'a mask') + ' and the server never returns the key itself.</p></div>';
  } else {
    html += '<p class="form-hint" style="margin:0 0 10px">No key needed — this provider runs on the owner\'s own subscription through the local bridge.</p>';
  }

  html += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:6px">' +
    '<button class="btn btn-primary" data-ops="ai-provider-save" onclick="aiSetSave()">Save</button>' +
    '<button class="btn btn-ghost" data-ops="ai-provider-test" onclick="aiSetTest()">Test</button>' +
    '</div>' +
    '<div id="aiSetOut" data-ops="ai-provider-result" style="margin-top:10px"></div>';

  el.innerHTML = html;
}

async function aiSetSave() {
  const item = AI_SET.items.filter(function (i) { return i.key === AI_SET.pick; })[0];
  if (!item) return;
  const out = document.getElementById('aiSetOut');
  const keyEl = document.getElementById('aiSetKey');
  const modelEl = document.getElementById('aiSetModel');
  const baseEl = document.getElementById('aiSetBaseUrl');
  if (AI_SET.busy) return;
  AI_SET.busy = true;
  if (out) out.innerHTML = '<p style="color:var(--text-secondary);margin:0">Saving…</p>';
  try {
    const body = { provider: item.key, select: true };
    if (modelEl && modelEl.value.trim()) body.model = modelEl.value.trim();
    if (baseEl) body.base_url = baseEl.value.trim();
    // A blank key field means "keep what is stored" — never overwrite a working key with nothing.
    if (keyEl && keyEl.value.trim()) body.api_key = keyEl.value.trim();
    const res = await API.post('/ai/providers', body);
    if (out) {
      out.innerHTML = '<p style="color:var(--success,#10b981);margin:0">Saved. ' + escapeHtml(item.label) +
        ' is now the provider for this workspace' +
        (res && res.key_set ? ' with key ' + escapeHtml(res.key_masked) : '') +
        (res && res.model ? ' — model ' + escapeHtml(res.model) : '') + '. Use Test to prove it answers.</p>';
    }
    toast('AI provider saved', 'success');
    // Refresh the list (key_set / masked / chosen) without losing the pick.
    const keep = AI_SET.pick;
    await aiSetLoad();
    AI_SET.pick = keep;
    const sel = document.getElementById('aiSetProviderSel');
    if (sel) sel.value = keep;
    aiSetFields();
  } catch (e) {
    if (out) out.innerHTML = '<p style="color:var(--error);margin:0">' + escapeHtml(e.message || 'Save failed') + '</p>';
  } finally {
    AI_SET.busy = false;
  }
}

async function aiSetTest() {
  const item = AI_SET.items.filter(function (i) { return i.key === AI_SET.pick; })[0];
  if (!item) return;
  const out = document.getElementById('aiSetOut');
  const btn = document.querySelector('[data-ops="ai-provider-test"]');
  if (AI_SET.busy) return;
  AI_SET.busy = true;
  if (btn) { btn.disabled = true; btn.textContent = 'Testing…'; }
  if (out) out.innerHTML = '<p style="color:var(--text-secondary);margin:0">Calling ' + escapeHtml(item.label) + '…</p>';
  try {
    const res = await API.post('/ai/test', { provider: item.key });
    if (!out) return;
    if (res && res.ok) {
      out.innerHTML = '<div style="border-left:3px solid var(--success,#10b981);padding-left:10px">' +
        '<p style="margin:0 0 4px"><strong>' + escapeHtml(res.label || item.label) + '</strong> answered in ' +
        escapeHtml(String(res.ms || 0)) + ' ms on <code>' + escapeHtml(res.model || '') + '</code>' +
        (res.provider === 'claude_subscription'
          ? ' (on the owner\'s own subscription)'
          : (res.platform_key ? ' (the platform\'s own key)' : '')) + ':</p>' +
        '<p style="margin:0;white-space:pre-wrap">' + escapeHtml(res.answer || '') + '</p></div>';
    } else {
      out.innerHTML = '<div style="border-left:3px solid var(--error);padding-left:10px">' +
        '<p style="margin:0"><strong>' + escapeHtml((res && res.label) || item.label) + ' did not answer:</strong> ' +
        escapeHtml((res && res.error) || 'no answer') + '</p></div>';
    }
  } catch (e) {
    if (out) out.innerHTML = '<p style="color:var(--error);margin:0">' + escapeHtml(e.message || 'Test failed') + '</p>';
  } finally {
    AI_SET.busy = false;
    if (btn) { btn.disabled = false; btn.textContent = 'Test'; }
  }
}

TAB_RENDERERS['ai-settings'] = aiSetShell;
TAB_LOADERS['ai-settings'] = aiSetLoad;
