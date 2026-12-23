/* CoreSwift ADMIN console module: telnyx
 *
 * My Workspace -> Telnyx SMS/Voice. Ported from the tenant console module
 * (www-app/coreswift/modules/telnyx.js, same screen) so the admin console entry opens the real
 * screen — configuration, numbers, send-a-text, number search — instead of a placeholder note.
 * Every call is the signed-in ACCOUNT's own Telnyx configuration (BYOK), never a platform default;
 * the platform-level screen is the separate `telnyx-admin` module.
 */


// ── Telnyx tab: the account's own Telnyx key, numbers and outbound SMS ─────────
const TX = { config: null, numbers: [], available: null };

function telnyxShell() {
  return pageHeader('Telnyx SMS/Voice', 'Send SMS and manage the numbers this account owns',
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'integrations\')">🔑 Telnyx credentials</button>') +
    '<div id="txConfig"><div class="loading-wrap"><div class="spinner"></div> Loading Telnyx configuration...</div></div>' +
    '<br><div id="txNumbers"><div class="loading-wrap"><div class="spinner"></div> Loading numbers...</div></div>' +
    '<br><div id="txSend"></div>' +
    '<br><div id="txAvailable"></div>' +
    '<br><div id="txActivity"></div>';
}

async function loadTelnyxTab() {
  const cfgEl = document.getElementById('txConfig');
  if (!cfgEl) return;
  let cfg = null, cfgErr = null, nums = [], numErr = null;
  try { cfg = await API.get('/telnyx/config'); } catch (e) { cfgErr = e.message; }
  try { const d = await API.get('/telnyx/numbers'); nums = (d && d.items) || []; } catch (e) { numErr = e.message; }
  TX.config = cfg; TX.numbers = nums;

  if (cfgErr) {
    cfgEl.innerHTML = icErr('Could not read the Telnyx configuration', cfgErr);
  } else {
    const on = !!(cfg && cfg.api_key_set);
    const mode = (cfg && cfg.mode) || 'none';
    const shared = mode === 'platform';   // the shared FLEET Telnyx account (managed by the platform)
    const modeLabel = shared ? 'shared fleet account' : mode;
    cfgEl.innerHTML = card('☎️ Telnyx configuration',
      '<p style="color:var(--text-secondary)">Mode: <strong>' + escapeHtml(modeLabel) + '</strong>' +
      (on ? ' · key <code>' + escapeHtml((cfg && cfg.api_key_masked) || '') + '</code>' : '') + '</p>' +
      (on
        ? '<p style="color:var(--text-secondary);margin:0">' + (shared
            ? 'Reads and sends below use the SHARED FLEET Telnyx account' +
              ((cfg && cfg.messaging_profile_id) ? ' (messaging profile <code>' + escapeHtml(cfg.messaging_profile_id) + '</code>)' : '') +
              '. Add your own Telnyx API key to send from your own account instead.'
            : 'Reads and sends below use the key stored on THIS account.') + '</p>'
        : '<p style="color:var(--text-secondary);margin:0"><strong>Telnyx is not configured for this account.</strong> Number search and sending both call ' +
          'api.telnyx.com, so nothing below can succeed until a key is stored. Add it here or under <em>Provider keys</em> in the ' +
          'Integration Center.</p>'),
      '<button class="btn ' + (on && !shared ? 'btn-secondary' : 'btn-primary') + ' btn-sm" onclick="txOpenKey()">' +
      (shared ? 'Add your own Telnyx key' : (on ? 'Replace Telnyx key' : 'Add Telnyx key')) + '</button>');
  }

  const numEl = document.getElementById('txNumbers');
  if (numErr) {
    numEl.innerHTML = icErr('Could not read this account\'s numbers', numErr);
  } else {
    const rows = TX.numbers.map(n => [
      '<code>' + escapeHtml(n.phone_number || '') + '</code>',
      escapeHtml(n.friendly_name || '—'),
      escapeHtml(n.provider || 'telnyx'),
      n.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">inactive</span>',
      '<button class="btn btn-ghost btn-xs" data-tx="release" data-id="' + escapeHtmlAttr(n.id) + '">Release</button>'
    ]);
    const sharedAcct = !!(TX.config && TX.config.mode === 'platform');
    numEl.innerHTML = card('📱 Numbers this account owns',
      '<p style="color:var(--text-secondary);margin:0">' + (sharedAcct
        ? 'Texts from this workspace leave from a number on the shared fleet account that the operator attached to it. Ask support to add or move a number.'
        : 'An outbound SMS can only be sent FROM a number listed here — the API refuses any other sender.') + '</p>',
      sharedAcct ? '' : '<button class="btn btn-primary btn-sm" onclick="txOpenAddNumber()">+ Add number</button>') +
      dataTable(['Number', 'Name', 'Provider', 'State', ''], rows,
        sharedAcct
          ? 'No number is attached to this workspace yet — ask support to attach a fleet number.'
          : 'No numbers on this account yet — add one, or search Telnyx for an available number below.');
  }
  txRenderSend();
  txRenderAvailable();
  txRenderActivity();
  txBind(document.getElementById('tabPanels'));
}

// Recent SMS activity: inbound replies and delivery receipts both land in this workspace's own
// event stream (`source=telnyx`), so a text received or a delivery confirmed is visible here.
async function txRenderActivity() {
  const el = document.getElementById('txActivity');
  if (!el) return;
  try {
    const d = await API.get('/events?source=telnyx&per_page=10');
    const rows = ((d && (d.events || d.items)) || []).map(ev => {
      const p = (ev && ev.payload) || {};
      const when = (ev && ev.created_at) ? String(ev.created_at).replace('T', ' ').slice(0, 16) : '';
      const kind = (ev && ev.event_type) || '';
      const detail = kind === 'sms.received'
        ? ((p.from || '') + ' → ' + (p.to || '') + ': ' + (p.text || ''))
        : ((p.phone || p.to || '') + ' · ' + (p.status || p.provider_status || '') + (p.detail ? ' — ' + p.detail : ''));
      return [escapeHtml(when), escapeHtml(kind), escapeHtml(detail)];
    });
    el.innerHTML = card('🎬 Recent SMS activity',
      dataTable(['When', 'What', 'Detail'], rows,
        'No texts or delivery receipts recorded for this workspace yet.'));
  } catch (e) {
    el.innerHTML = card('🎬 Recent SMS activity',
      '<p style="color:var(--text-secondary);margin:0">Could not read the SMS activity: ' + escapeHtml(e.message) + '</p>');
  }
}

function txConfigured() { return !!(TX.config && TX.config.api_key_set); }

function txRenderSend() {
  const el = document.getElementById('txSend');
  if (!el) return;
  const options = TX.numbers.filter(n => n.is_active)
    .map(n => '<option value="' + escapeHtmlAttr(n.phone_number) + '">' + escapeHtml(n.phone_number) + '</option>').join('');
  const blocked = !txConfigured()
    ? 'Telnyx is not configured for this account — add a key above before sending.'
    : (TX.numbers.length === 0
        ? 'This account owns no numbers yet, and the API only sends from a number you own.'
        : '');
  el.innerHTML = card('✉️ Send an SMS',
    (blocked ? '<p style="color:var(--text-secondary)">' + escapeHtml(blocked) + '</p>' : '') +
    '<div class="form-group"><label for="txFrom">From</label><select id="txFrom">' + (options || '<option value="">no numbers</option>') + '</select></div>' +
    '<div class="form-group"><label>To</label><input type="text" id="txTo" placeholder="+15551234567" autocomplete="off"></div>' +
    '<div class="form-group"><label>Message</label><input type="text" id="txBody" placeholder="Hello from CoreSwift" autocomplete="off"></div>',
    '<button class="btn btn-primary btn-sm" id="txSendBtn"' + (blocked ? ' disabled' : '') + '>Send SMS</button>');
  const b = document.getElementById('txSendBtn');
  if (b) b.addEventListener('click', txSend);
}

async function txSend() {
  const el = document.getElementById('txSendBtn');
  const from = document.getElementById('txFrom').value.trim();
  const to = document.getElementById('txTo').value.trim();
  const body = document.getElementById('txBody').value.trim();
  if (!from || !to || !body) { toast('From, To and Message are all required', 'error'); return; }
  if (el) el.disabled = true;
  try {
    const r = await API.post('/telnyx/send-sms', { from: from, to: to, body: body });
    // A WITHHELD NUMBER IS NOT A SENT TEXT (2026-11-22). The API answers `suppressed` when the
    // number is in the range reserved for fiction: nothing was attempted and nothing was charged,
    // so reporting "SMS sent" would be a lie the operator could only discover from the bill.
    if (r && r.status === 'suppressed') {
      toast('Not sent — ' + ((r && r.detail) || 'this number cannot receive a text'), 'error');
    } else {
      toast('SMS sent — ' + ((r && r.status) || 'ok'), 'success');
    }
    document.getElementById('txBody').value = '';
  } catch (e) {
    toast('Send failed: ' + e.message, 'error');
  } finally {
    if (el) el.disabled = false;
  }
}

function txRenderAvailable() {
  const el = document.getElementById('txAvailable');
  if (!el) return;
  let body = '<p style="color:var(--text-secondary)">Searches Telnyx for numbers you can buy. This call goes straight to api.telnyx.com with this account\'s key.</p>';
  if (TX.available === null) {
    body += '<div class="form-group"><label for="txFilter">Starts with</label>' +
      '<input type="text" id="txFilter" value="305" autocomplete="off"><span class="form-hint">Area code or prefix.</span></div>';
  } else {
    const rows = (TX.available || []).map(n => [
      '<code>' + escapeHtml(n.phone_number || '') + '</code>',
      escapeHtml(n.region || '—'),
      escapeHtml(n.rate_center || '—'),
      escapeHtml(n.cost || '—'),
      '<button class="btn btn-secondary btn-xs" data-tx="claim" data-number="' + escapeHtmlAttr(n.phone_number || '') + '">Claim</button>'
    ]);
    body = dataTable(['Number', 'Region', 'Rate center', 'Monthly', ''], rows,
      'Telnyx returned no numbers for that search.') +
      '<button class="btn btn-ghost btn-sm" style="margin-top:8px" id="txSearchAgain">Search again</button>';
  }
  el.innerHTML = card('🔎 Search available numbers', body,
    TX.available === null ? '<button class="btn btn-secondary btn-sm" id="txSearchBtn"' + (txConfigured() ? '' : ' disabled') + '>Search Telnyx</button>' : '');
  const sb = document.getElementById('txSearchBtn');
  if (sb) sb.addEventListener('click', txSearchAvailable);
  const sa = document.getElementById('txSearchAgain');
  if (sa) sa.addEventListener('click', () => { TX.available = null; txRenderAvailable(); txBind(document.getElementById('tabPanels')); });
  txBind(el);
}

async function txSearchAvailable() {
  const filter = (document.getElementById('txFilter') || {}).value || '305';
  const btn = document.getElementById('txSearchBtn');
  if (btn) btn.disabled = true;
  try {
    const d = await API.get('/telnyx/available?filter=' + encodeURIComponent(filter.trim()) + '&limit=10');
    TX.available = (d && d.items) || [];
    txRenderAvailable();
  } catch (e) {
    TX.available = [];
    txRenderAvailable();
    toast('Search failed: ' + e.message, 'error');
  }
}

function txOpenKey() {
  showModal('Telnyx API key',
    '<p style="color:var(--text-secondary);margin-bottom:14px">Stored on THIS account only, for the <code>telnyx</code> provider — the same slot the Integration Center writes. Never a platform-wide default.</p>' +
    '<div class="form-group"><label>API key</label>' +
    '<input type="password" id="txKey" placeholder="KEY..." autocomplete="off"></div>' +
    '<div class="form-group"><label>Messaging profile ID (optional)</label>' +
    '<input type="text" id="txProfile" autocomplete="off"><span class="form-hint">Only needed if your Telnyx account sends through a messaging profile.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="txKeySave">Save key</button>');
  const b = document.getElementById('txKeySave');
  if (b) b.addEventListener('click', async () => {
    const key = document.getElementById('txKey').value.trim();
    if (!key) { toast('Enter the API key', 'error'); return; }
    b.disabled = true;
    const payload = { api_key: key };
    const prof = document.getElementById('txProfile').value.trim();
    if (prof) payload.messaging_profile_id = prof;
    try {
      await API.put('/telnyx/config', payload);
      closeModal(); toast('Telnyx configuration saved for this account', 'success'); await loadTelnyxTab();
    } catch (e) { toast('Could not save: ' + e.message, 'error'); b.disabled = false; }
  });
}

function txOpenAddNumber() {
  showModal('Add a number to this account',
    '<p style="color:var(--text-secondary);margin-bottom:14px">If Telnyx does not already own this number on your account, claiming it can PURCHASE it and incur a Telnyx charge. Only add numbers you already own or intend to buy.</p>' +
    '<div class="form-group"><label>Number (E.164)</label>' +
    '<input type="text" id="txNewNumber" placeholder="+13055551234" autocomplete="off"></div>' +
    '<div class="form-group"><label>Friendly name (optional)</label>' +
    '<input type="text" id="txNewName" autocomplete="off"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="txAddSave">Add number</button>');
  const b = document.getElementById('txAddSave');
  if (b) b.addEventListener('click', async () => {
    const number = document.getElementById('txNewNumber').value.trim();
    if (!number) { toast('Enter the number', 'error'); return; }
    b.disabled = true;
    const payload = { number: number };
    const nm = document.getElementById('txNewName').value.trim();
    if (nm) payload.friendly_name = nm;
    try {
      await API.post('/telnyx/numbers', payload);
      closeModal(); toast('Number added', 'success'); await loadTelnyxTab();
    } catch (e) { toast('Could not add: ' + e.message, 'error'); b.disabled = false; }
  });
}

async function txRelease(id) {
  const sharedAcct = !!(TX.config && TX.config.mode === 'platform');
  const ask = sharedAcct
    ? 'Detach this number from this workspace? Texts to it will stop arriving here; the number stays on the fleet account.'
    : 'Release this number from your account? Inbound SMS to it will stop arriving as leads.';
  if (!confirmThen(ask)) return;
  try {
    await API.del('/telnyx/numbers/' + encodeURIComponent(id));
    toast(sharedAcct ? 'Number detached' : 'Number released', 'success'); await loadTelnyxTab();
  } catch (e) { toast('Could not release: ' + e.message, 'error'); }
}

async function txClaim(number) {
  if (!number) return;
  if (!confirmThen('Claim ' + number + '? If your Telnyx account does not own it, this PURCHASES it and can incur a charge.')) return;
  try {
    await API.post('/telnyx/numbers', { number: number });
    toast(number + ' added to this account', 'success');
    TX.available = null; await loadTelnyxTab();
  } catch (e) { toast('Could not claim: ' + e.message, 'error'); }
}

function txBind(root) {
  if (!root) return;
  root.querySelectorAll('[data-tx]').forEach(b => {
    b.addEventListener('click', () => {
      const act = b.getAttribute('data-tx');
      if (act === 'release') txRelease(b.getAttribute('data-id'));
      else if (act === 'claim') txClaim(b.getAttribute('data-number'));
    });
  });
}

// ── Ada campaign triggers ── RETIRED 2026-10-02 (kanban t_434b240b) ────────────
// This card mapped a CoreSwift event to an AdaSwift campaign. Live measurement: nothing ever read a
// trigger's `trigger_on`, so a mapping could never fire a campaign, and its routes
// (`/native/apps/ada-campaigns`) are gone. The manual connector push is the only path to AdaSwift.
TAB_RENDERERS['telnyx'] = telnyxShell;
TAB_LOADERS['telnyx'] = loadTelnyxTab;
// The ADMIN_MENU entry `telnyx-admin` rendered a placeholder ("Configure Telnyx provider settings
// for all tenants.") and nothing else, while this screen — config, numbers, send-a-text, search —
// has been here and wired since the module shipped. Same shell, same loader: an operator reaching
// the admin entry now gets the working screen instead of a dead end. (Nothing platform-wide is
// writable through the API: /api/telnyx/config writes THIS account's BYOK row, exactly as the
// Integration Center does, and the install-wide key is read-only from the environment.)
TAB_RENDERERS['telnyx-admin'] = telnyxShell;
TAB_LOADERS['telnyx-admin'] = loadTelnyxTab;
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['telnyx'] = () => telnyxShell();

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['telnyx-admin'] = () => telnyxShell();
