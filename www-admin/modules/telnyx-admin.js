/* CoreSwift ADMIN console module: telnyx-admin
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── Telnyx Admin (real panel, 2026-11-09) ────────────────────────────────────────────────
// Replaces a placeholder screen. GET /api/telnyx/config, PUT /api/telnyx/config and
// GET /api/telnyx/available already existed, so the console told the operator a key could be
// configured while offering no field to paste it into. Every value rendered here is read back
// from those routes — nothing on this screen is a literal.
function telnyxAdminShell() {
  return pageHeader('Telnyx Admin', 'The platform-level Telnyx transport behind SMS and voice',
    '<button class="btn btn-secondary btn-sm" onclick="loadTelnyxAdmin()">🔄 Reload</button>') +
    '<div id="telnyxWrap"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the Telnyx configuration…</div></div>';
}

async function loadTelnyxAdmin() {
  const wrap = document.getElementById('telnyxWrap');
  if (!wrap) return;                 // the tab was switched away mid-load
  wrap.innerHTML = '<div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the Telnyx configuration…</div>';
  try {
    renderTelnyxAdmin(await API.get('/telnyx/config'));
  } catch (e) {
    wrap.innerHTML = '<div class="card" style="text-align:center;padding:40px">' +
      '<p style="color:var(--error)">Failed to load the Telnyx configuration: ' + escapeHtml(e.message) + '</p>' +
      '<button class="btn btn-secondary btn-sm" onclick="loadTelnyxAdmin()">Retry</button></div>';
  }
}

function renderTelnyxAdmin(d) {
  const wrap = document.getElementById('telnyxWrap');
  if (!wrap) return;
  const mode = (d && d.mode) || 'none';
  const badge = mode === 'byok' ? '<span class="badge badge-success">● this account\'s own key</span>'
    : (mode === 'global' ? '<span class="badge badge-primary">● platform key</span>'
    : '<span class="badge badge-error">● not configured</span>');
  const row = (label, value, hint) =>
    '<div class="config-item"><div class="config-info"><div class="config-label">' + label + '</div>' +
    (hint ? '<div class="config-desc">' + hint + '</div>' : '') + '</div>' +
    '<div style="font-size:.86rem;color:var(--text-primary);text-align:right;word-break:break-all">' + value + '</div></div>';

  let html = '<div class="card" style="margin-bottom:20px"><div class="card-header">Provider status</div><div class="card-body"><div class="config-list">';
  html += row('Status', badge, mode === 'none'
    ? 'No key is stored, so SMS and voice calls cannot be made.'
    : 'Calls authenticate with the key described below.');
  html += row('Stored key', escapeHtml((d && d.api_key_masked) || '—'),
    'Shown masked only. The stored secret is never returned in full.');
  html += row('Messaging profile', escapeHtml((d && d.messaging_profile_id) || '—'),
    'The Telnyx messaging profile SMS is sent under.');
  html += row('Voice profile', escapeHtml((d && d.profile_id) || '—'),
    'The Telnyx connection used for voice.');
  if (d && d.message) html += row('Note', escapeHtml(d.message), '');
  html += '</div></div></div>';

  html += '<div class="card"><div class="card-header">Save a key</div><div class="card-body">' +
    '<p class="config-desc" style="margin-bottom:14px">Paste the Telnyx API key for this account. It is encrypted before it is stored.</p>' +
    '<div class="form-group" style="margin-bottom:12px"><label class="form-label">API key</label>' +
    '<input class="form-input" id="tx_api_key" type="password" placeholder="KEY…" autocomplete="off" value=""></div>' +
    '<div class="form-group" style="margin-bottom:12px"><label class="form-label">Messaging profile ID (optional)</label>' +
    '<input class="form-input" id="tx_msg_profile" placeholder="optional" value="' + escapeHtml((d && d.messaging_profile_id) || '') + '"></div>' +
    '<div class="form-group" style="margin-bottom:16px"><label class="form-label">Voice profile / connection ID (optional)</label>' +
    '<input class="form-input" id="tx_profile" placeholder="optional" value="' + escapeHtml((d && d.profile_id) || '') + '"></div>' +
    '<button class="btn btn-primary" onclick="saveTelnyxAdmin()">Save configuration</button> ' +
    '<button class="btn btn-secondary" onclick="loadTelnyxNumbers()">Show numbers on this account</button>' +
    '<div id="txNumbers" style="margin-top:16px"></div>' +
    '</div></div>';
  wrap.innerHTML = html;
  // Inbound signing key (kanban t_e2017eb0) — rendered by loadTelnyxSigningKey() from
  // GET /api/admin/telnyx-config, so this screen shows the key the TWO PUBLIC RECEIVERS actually
  // verify with (server environment first, then the value saved here).
  const signBox = document.createElement('div');
  signBox.id = 'txSigning';
  signBox.style.marginTop = '20px';
  wrap.appendChild(signBox);
  loadTelnyxSigningKey();
}

// ========== TELNYX INBOUND SIGNING KEY (kanban t_e2017eb0) ==========
// Telnyx signs every inbound call and SMS delivery with the ACCOUNT's Ed25519 key. While no key is
// configured, POST /api/telnyx/webhook and POST /api/telnyx/sms-webhook answer
// 503 telnyx_verification_not_configured and apply NOTHING — inbound calls and SMS are dead. The
// receivers read TELNYX_PUBLIC_KEY from the deploy environment FIRST, then the row this panel
// writes, so saving here turns inbound verification on with no file edit and no restart.
async function loadTelnyxSigningKey() {
  const box = document.getElementById('txSigning');
  if (!box) return;                 // the tab was switched away mid-load
  box.innerHTML = '<div class="card"><div class="card-body" style="color:var(--text-muted)">Reading the inbound signing key…</div></div>';
  try {
    renderTelnyxSigning(await API.get('/admin/telnyx-config'));
  } catch (e) {
    box.innerHTML = '<div class="card"><div class="card-body" style="text-align:center">' +
      '<p style="color:var(--error)">Could not read the inbound signing key: ' + escapeHtml(e.message) + '</p>' +
      '<button class="btn btn-secondary btn-sm" onclick="loadTelnyxSigningKey()">Retry</button></div></div>';
  }
}

function renderTelnyxSigning(d) {
  const box = document.getElementById('txSigning');
  if (!box) return;
  const on = !!(d && d.configured);
  const src = (d && d.source) || 'none';
  const srcLabel = src === 'env' ? 'server environment (TELNYX_PUBLIC_KEY)'
    : (src === 'config' ? 'saved from this panel' : 'nothing configured');
  const row = (label, value, hint) =>
    '<div class="config-item"><div class="config-info"><div class="config-label">' + label + '</div>' +
    (hint ? '<div class="config-desc">' + hint + '</div>' : '') + '</div>' +
    '<div style="font-size:.86rem;color:var(--text-primary);text-align:right;word-break:break-all">' + value + '</div></div>';

  let html = '<div class="card"><div class="card-header">📞 Inbound webhook signing key</div><div class="card-body"><div class="config-list">';
  html += row('Inbound calls & SMS',
    on ? '<span class="badge badge-success">● can be received</span>'
       : '<span class="badge badge-error">● refused — nothing is applied</span>',
    'Telnyx signs every delivery. With no key the two public receivers answer 503 and drop the event.');
  html += row('Key in use', escapeHtml(srcLabel),
    'The server environment wins whenever it carries a key; otherwise the value saved here is used.');
  if (d && d.public_key_preview) {
    html += row('Saved key', escapeHtml(d.public_key_preview),
      'A public key is not a secret — this is shown so you can tell WHICH key is in force.');
  }
  if (d && d.note) html += row('Status', escapeHtml(d.note), '');
  html += '</div>';
  if (d && d.env_set) {
    html += '<p class="config-desc" style="margin-top:12px">The server environment carries a key, so a value saved here is ignored until that environment variable is cleared.</p>';
  }
  html += '<div class="form-group" style="margin-top:14px"><label class="form-label">Account public key (base64, 32 bytes)</label>' +
    '<input class="form-input" id="tx_pubkey" placeholder="paste the ACCOUNT public key from Telnyx Mission Control" autocomplete="off" value=""></div>' +
    '<p class="config-desc" style="margin-bottom:12px">Telnyx Mission Control → Account settings → Public key (Show). This is the PUBLIC half only — never paste the API key here.</p>' +
    '<button class="btn btn-primary" onclick="saveTelnyxSigningKey()">Save signing key</button> ' +
    '<button class="btn btn-danger" onclick="clearTelnyxSigningKey()">Clear saved key</button>' +
    '</div></div>';
  box.innerHTML = html;
}

async function saveTelnyxSigningKey() {
  const el = document.getElementById('tx_pubkey');
  const key = el ? el.value.trim() : '';
  if (!key) { toast('Paste the account public key first.', 'warning'); return; }
  try {
    const d = await API.put('/admin/telnyx-config', { public_key: key });
    toast(d.configured
      ? 'Signing key saved — inbound calls and SMS can be verified now.'
      : 'Saved, but inbound verification is still off — check the status line.', d.configured ? 'success' : 'warning');
    renderTelnyxSigning(d);
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

async function clearTelnyxSigningKey() {
  if (!confirm('Remove the signing key saved here? Inbound Telnyx calls and SMS will be REFUSED (503) until a key is set again or the server environment carries one.')) return;
  try {
    const d = await API.put('/admin/telnyx-config', { clear_public_key: true });
    toast(d.configured
      ? 'Saved key removed — the server environment still carries one, so inbound verification stays on.'
      : 'Saved key removed — inbound Telnyx deliveries are refused until a key is set.', d.configured ? 'success' : 'warning');
    renderTelnyxSigning(d);
  } catch (e) {
    toast('Could not clear the key: ' + e.message, 'error');
  }
}

async function saveTelnyxAdmin() {
  const v = id => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const key = v('tx_api_key');
  if (!key) { toast('Paste the Telnyx API key first — a blank save would store an empty secret.', 'warning'); return; }
  try {
    await API.put('/telnyx/config', {
      api_key: key,
      profile_id: v('tx_profile') || null,
      messaging_profile_id: v('tx_msg_profile') || null
    });
    toast('Telnyx configuration saved.', 'success');
    loadTelnyxAdmin();
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

async function loadTelnyxNumbers() {
  const box = document.getElementById('txNumbers');
  if (!box) return;
  box.innerHTML = '<div style="color:var(--text-muted)">Reading the numbers on this account…</div>';
  try {
    const d = await API.get('/telnyx/available');
    const items = (d && d.items) || [];
    box.innerHTML = items.length
      ? '<div class="config-label" style="margin-bottom:8px">Numbers on this account</div><ul style="margin:0;padding-left:18px">' +
        items.map(n => '<li>' + escapeHtml(n.phone_number || n.number || JSON.stringify(n)) + '</li>').join('') + '</ul>'
      : '<div style="color:var(--text-muted)">The provider returned no numbers.</div>';
  } catch (e) {
    box.innerHTML = '<div style="color:var(--error)">Could not read numbers: ' + escapeHtml(e.message) + '</div>';
  }
}
TAB_RENDERERS['telnyx-admin'] = () => telnyxAdminShell();

TAB_LOADERS['telnyx-admin'] = async () => { await loadTelnyxAdmin(); };
