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
    : ((mode === 'platform' || mode === 'global') ? '<span class="badge badge-primary">● shared fleet account</span>'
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

  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">Shared fleet Telnyx account</div><div class="card-body">' +
    '<p class="config-desc" style="margin-bottom:14px">One Telnyx account carries every workspace that has not brought its own key. ' +
    'The API key is encrypted before it is stored and is never shown again in full. Saving a messaging profile also points its ' +
    'inbound webhook at <code>' + escapeHtml((d && d.inbound_webhook_url) || 'https://app.coreswiftcrm.com/api/telnyx/sms-webhook') + '</code>.</p>' +
    '<div class="form-group" style="margin-bottom:12px"><label class="form-label">Fleet API key</label>' +
    '<input class="form-input" id="tx_api_key" type="password" placeholder="KEY…" autocomplete="off" value=""></div>' +
    '<div class="form-group" style="margin-bottom:12px"><label class="form-label">Messaging profile ID</label>' +
    '<input class="form-input" id="tx_msg_profile" placeholder="the profile every fleet text leaves through" value="' + escapeHtml((d && d.messaging_profile_id) || '') + '"></div>' +
    '<div class="form-group" style="margin-bottom:16px"><label class="form-label">Voice profile / connection ID (optional)</label>' +
    '<input class="form-input" id="tx_profile" placeholder="optional" value="' + escapeHtml((d && d.profile_id) || '') + '"></div>' +
    '<button class="btn btn-primary" onclick="saveTelnyxAdmin()">Save fleet account</button> ' +
    '<button class="btn btn-danger" onclick="clearTelnyxFleetKey()">Clear fleet key</button>' +
    '</div></div>';
  html += '<div class="card"><div class="card-header">Numbers on the fleet account</div><div class="card-body">' +
    '<p class="config-desc" style="margin-bottom:14px">Attach an existing fleet number to a workspace: a text sent to that number then lands in that workspace, and the workspace sends from it. ' +
    'Telnyx is asked first, so a number nobody owns cannot be attached.</p>' +
    '<div class="form-group" style="margin-bottom:10px"><label class="form-label">Number (E.164)</label>' +
    '<input class="form-input" id="tx_fleet_number" placeholder="+1305…" autocomplete="off" value=""></div>' +
    '<div class="form-group" style="margin-bottom:12px"><label class="form-label">Workspace slug</label>' +
    '<input class="form-input" id="tx_fleet_slug" placeholder="e.g. swiftsoftware" autocomplete="off" value=""></div>' +
    '<button class="btn btn-primary" onclick="attachFleetNumber()">Attach number</button>' +
    '<div id="txFleetNumbers" style="margin-top:16px"></div>' +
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
  loadFleetNumbers();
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
  const fleet = (d && d.fleet) || null;
  if (fleet) {
    html += row('Fleet API key', fleet.api_key_set
        ? '<span class="badge badge-success">● stored</span> <code>' + escapeHtml(fleet.api_key_masked || '') + '</code>'
        : '<span class="badge badge-error">● not stored</span>',
      'The shared Telnyx account key every workspace without its own key sends with.');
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
  const payload = {
    messaging_profile_id: v('tx_msg_profile'),
    profile_id: v('tx_profile')
  };
  const key = v('tx_api_key');
  if (key) payload.api_key = key;
  if (!key && !payload.messaging_profile_id && !payload.profile_id) {
    toast('Paste the fleet Telnyx API key first — a blank save would store nothing.', 'warning'); return;
  }
  try {
    const d = await API.put('/admin/telnyx-config', payload);
    toast('Fleet Telnyx account saved. ' + ((d && d.webhook_note) || '') + ' Inbound verification: ' +
      ((d && d.configured) ? 'ON' : 'OFF — paste the account public key below'), (d && d.configured) ? 'success' : 'warning');
    loadTelnyxAdmin();
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

async function clearTelnyxFleetKey() {
  if (!confirm('Clear the fleet Telnyx API key? Every workspace on the shared account stops sending until a key is saved again.')) return;
  try {
    const d = await API.put('/admin/telnyx-config', { clear_api_key: true });
    toast('Fleet Telnyx API key cleared.', 'warning');
    loadTelnyxAdmin();
  } catch (e) {
    toast('Could not clear the fleet key: ' + e.message, 'error');
  }
}

async function loadFleetNumbers() {
  const box = document.getElementById('txFleetNumbers');
  if (!box) return;
  box.innerHTML = '<div style="color:var(--text-muted)">Reading the numbers on the fleet account…</div>';
  try {
    const d = await API.get('/admin/telnyx-numbers');
    const items = (d && d.items) || [];
    if (!items.length) {
      box.innerHTML = '<div style="color:var(--text-muted)">No fleet number is attached to any workspace yet.</div>';
      return;
    }
    box.innerHTML = '<div class="config-label" style="margin-bottom:8px">Attached numbers</div>' +
      '<table class="data-table"><thead><tr><th>Number</th><th>Workspace</th><th></th></tr></thead><tbody>' +
      items.map(n => '<tr><td><code>' + escapeHtml(n.phone_number || '') + '</code></td>' +
        '<td>' + escapeHtml(n.tenant_name || '') + ' <span style="color:var(--text-muted)">(' + escapeHtml(n.tenant_slug || '') + ')</span></td>' +
        '<td><button class="btn btn-ghost btn-xs" onclick="detachFleetNumber(\'' + escapeHtmlAttr(n.id || '') + '\')">Detach</button></td></tr>').join('') +
      '</tbody></table>';
  } catch (e) {
    box.innerHTML = '<div style="color:var(--error)">Could not read the fleet numbers: ' + escapeHtml(e.message) + '</div>';
  }
}

async function attachFleetNumber() {
  const v = id => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const number = v('tx_fleet_number');
  const slug = v('tx_fleet_slug');
  if (!number || !slug) { toast('A number and a workspace slug are both required.', 'warning'); return; }
  try {
    const d = await API.post('/admin/telnyx-numbers', { number: number, tenant_slug: slug });
    toast((d && d.moved ? 'Moved ' : 'Attached ') + number + ' to ' + ((d && d.tenant_name) || slug), 'success');
    loadFleetNumbers();
  } catch (e) {
    toast('Could not attach: ' + e.message, 'error');
  }
}

async function detachFleetNumber(id) {
  if (!id) return;
  if (!confirm('Detach this number from its workspace? Texts to it will no longer route anywhere. Nothing is released at Telnyx.')) return;
  try {
    await API.del('/admin/telnyx-numbers/' + encodeURIComponent(id));
    toast('Number detached.', 'success');
    loadFleetNumbers();
  } catch (e) {
    toast('Could not detach: ' + e.message, 'error');
  }
}
TAB_RENDERERS['telnyx-admin'] = () => telnyxAdminShell();

TAB_LOADERS['telnyx-admin'] = async () => { await loadTelnyxAdmin(); };
