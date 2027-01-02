/* CoreSwift console module: integrations
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


function showNativeConfigModal(appSlug, cfg) {
  const val = cfg ? JSON.stringify(cfg, null, 2) : '{\n  "base_url": "http://127.0.0.1:8080"\n}';
  showModal('Native App Config — ' + (appSlug || 'new app'),
    '<div class="form-group"><label>App Slug *</label><input type="text" id="naSlug" value="' + escapeHtmlAttr(appSlug || '') + '"' + (appSlug ? ' readonly' : '') + ' placeholder="adaswift"></div>' +
    '<div class="form-group"><label>Config (JSON)</label><textarea id="naConfig" rows="10" spellcheck="false" style="font-family:monospace">' + escapeHtml(val) + '</textarea></div>' +
    '<p class="form-hint">Stored in app_admin_configs; the native connector layer reads it at call time (base URL, tokens, feature flags).</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="native-app-config-save" onclick="saveNativeConfig()">Save Config</button>', true);
}

async function saveNativeConfig() {
  const slugEl = document.getElementById('naSlug');
  const cfgEl = document.getElementById('naConfig');
  const slug = slugEl ? slugEl.value.trim() : '';
  const raw = cfgEl ? cfgEl.value.trim() : '';
  if (!slug) { toast('App slug is required', 'error'); return; }
  let cfg;
  try { cfg = raw ? JSON.parse(raw) : {}; }
  catch(e) { toast('Config is not valid JSON', 'error'); return; }
  try {
    await API.call('PATCH', '/native/apps/admin/' + encodeURIComponent(slug), cfg);
    closeModal();
    toast('Config saved for ' + slug, 'success');
    if (TAB_LOADERS['native-apps']) TAB_LOADERS['native-apps']();
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

// ========== MODAL GENERATORS ==========
// ── INTEGRATION CENTER ───────────────────────────────────────────────────────
// One surface for every credential this account owns (BYOK), sourced from the API —
// never from a hardcoded list:
//   GET    /native/apps                    -> the first-party capture connectors
//   GET    /native/apps/:slug/status       -> THIS account's connection state
//   POST   /native/apps/:slug/test         -> live test, stores nothing
//   POST   /native/apps/:slug/connect      -> test, then store the credentials
//   POST   /native/apps/:slug/disconnect   -> forget the credentials
//   GET    /available-providers            -> the provider catalogue (DB-backed)
//   GET    /provider-keys                  -> stored keys, returns {count, items}
//   POST   /provider-keys                  -> upsert a key
//   PATCH  /provider-keys/:provider        -> toggle is_active without resending the secret
//   DELETE /provider-keys/:provider        -> remove
//
// What this replaced, so nobody reintroduces it: the old view hardcoded ten providers
// (five of which do not exist in available_providers, so saving them always 422'd),
// named none of the six native connectors, and read the key list as a bare array even
// though the API returns {count, items} — which is why every provider read
// "Not connected" no matter what the account had stored.

const IC = { apps: [], status: {}, providers: [], keys: {}, payment: null, overview: null, isAdmin: false, loaded: false };

const IC_ADMIN_ROLES = ['owner', 'account_owner', 'admin', 'agency_admin'];

// The sister products, as cross-sell/upgrade paths. A tenant who already runs one of
// these and not CoreSwift is exactly who the upsell targets.
const IC_SISTERS = [
  { slug:'funnelswift',          name:'FunnelSwift',          url:'https://app.funnelswift.net',         pitch:'Sales funnels and landing pages. Funnel opt-ins land in CoreSwift as contacts.' },
  { slug:'workflowswift',        name:'WorkflowSwift',        url:'https://app.workflowswift.com',       pitch:'Workflow automation on n8n — enrich and route leads before they reach the CRM.' },
  { slug:'missedcall-responder', name:'MissedCall Respondr', url:'https://app.missedcallrespondr.com',   pitch:'Missed-call text-back. Every recovered caller becomes a lead in CoreSwift.' },
  { slug:'adaswift',             name:'AdaSwift',             url:'https://app.adaswift.com',            pitch:'Accessibility scanning and client reporting for agencies.' },
  { slug:'multi-directory',      name:'Multi-Directory',      url:'https://zaarhub.com',                 pitch:'Publish and follow up across business directories.' },
  { slug:'incentiveswift',       name:'IncentiveSwift',       url:'https://app.incentiveswift.com',      pitch:'Loyalty programmes and rewards campaigns. Pull its campaigns and contacts into the CRM, push CRM contacts into a programme.' },
];

// Pre-filled API base per connector. The connector health-checks <base>/api/health
// (WorkflowSwift: <base>/health, FunnelSwift: <base>/v1/health), so a wrong value is
// caught by the test before anything is stored.
const IC_BASE_DEFAULT = {
  'adaswift': 'https://app.adaswift.com',
  'funnelswift': 'https://app.funnelswift.net',
  'workflowswift': 'https://app.workflowswift.com',
  'missedcall-responder': 'https://app.missedcallrespondr.com',
  'multi-directory': 'https://zaarhub.com',
  'incentiveswift': 'https://app.incentiveswift.com'
};

const IC_FIELD_LABEL = { api_key: 'API Key', base_url: 'API Base URL', webhook_secret: 'Webhook Secret',
  publishable_key: 'Publishable key', webhook_signing_secret: 'Webhook signing secret',
  tokenization_key: 'Tokenization key (Collect.js)', username: 'Gateway username', terminal_id: 'Terminal id' };

const IC_FIELD_HINT = {
  base_url: 'The address this app answers on, e.g. https://app.funnelswift.net — the connection test calls it directly.',
  webhook_secret: 'The signing secret this app sends with its webhook payloads.',
  // The three payment processors (kanban t_4241f51d). Every value below is sealed with the account's
  // other credentials and is never shown back in full.
  publishable_key: 'Stripe publishable key (pk_live_… / pk_test_…). This is the key a checkout page may show; it is stored sealed beside the secret key.',
  webhook_signing_secret: 'The signing secret for the webhook address shown beside the slot (Stripe whsec_…, NMI webhook signing key, EPI whsec_…). Without it every delivery is refused as unsigned.',
  tokenization_key: "NMI's Collect.js tokenization key — the PUBLIC key a checkout page loads to tokenize a card.",
  username: 'NMI gateway username. Only needed if your account queries with username/password instead of a security key.',
  terminal_id: 'EPI / Merchant360 terminal id. Only needed for card-present sales; online checkout does not use it.'
};

const IC_PROVIDER_ICON = { brain:'🤖', mail:'✉️', newspaper:'📰', database:'🗄️', key:'🔑', phone:'📱', message:'💬', chart:'📈', search:'🔎', globe:'🌐' };

function icIsAdmin() {
  return !!(STATE.user && IC_ADMIN_ROLES.indexOf(STATE.user.role) >= 0);
}

function icBind(el) {
  el.querySelectorAll('[data-ic]').forEach(b => {
    b.addEventListener('click', () => {
      const act = b.getAttribute('data-ic');
      const slug = b.getAttribute('data-slug');
      const provider = b.getAttribute('data-provider');
      const id = b.getAttribute('data-id');
      if (act === 'connect') icOpenConnect(slug);
      else if (act === 'disconnect') icDisconnectApp(slug);
      else if (act === 'provider') icOpenProvider(provider);
      else if (act === 'provider-del') icDeleteProvider(provider);
      else if (act === 'pp-test') icTestProcessor(provider);
      else if (act === 'pp-active') icSetActiveProcessor(provider);
      else if (act === 'sync') icSyncOpen(slug);
      else if (act === 'history') icSyncHistory(slug);
    });
  });
  el.querySelectorAll('[data-ic-toggle]').forEach(c => {
    c.addEventListener('change', () => icToggleProvider(c.getAttribute('data-ic-toggle'), c.checked));
  });
}

async function loadIntegrationCenter() {
  IC.isAdmin = icIsAdmin();
  await Promise.all([icLoadApps(), icLoadProviders(), icLoadOverview()]);
  icLoadIncentiveSwift();
  icRenderUpgradePaths();
  IC.loaded = true;
}

// ── Native connectors: the capture apps that push leads INTO CoreSwift ──
async function icLoadApps() {
  const wrap = document.getElementById('icNativeWrap');
  if (!wrap) return;
  let apps = [];
  try {
    const d = await API.get('/native/apps');
    apps = (d && d.apps) || [];
  } catch (e) {
    wrap.innerHTML = icErr('Could not load native connectors', e.message);
    return;
  }
  IC.apps = apps;

  // Connection state is per-connector (and per-account) — one call each, in parallel.
  const status = {};
  await Promise.all(apps.map(async a => {
    try { status[a.slug] = await API.get('/native/apps/' + encodeURIComponent(a.slug) + '/status'); }
    catch (e) { status[a.slug] = { connected: false, status_error: e.message }; }
  }));
  IC.status = status;
  icRenderApps();
}

function icRenderApps() {
  const el = document.getElementById('icNativeWrap');
  if (!el) return;
  const rows = IC.apps.map(a => {
    const st = IC.status[a.slug] || {};
    const connected = !!st.connected;
    const access = a.access_level === 'admin_tenant' ? 'This account' : 'Platform admin';

    let statusCell;
    if (connected) {
      statusCell = '<span class="status-dot connected"></span> ' +
        (st.last_test_ok === false
          ? '<span class="badge badge-warning">connected, last test failed</span>'
          : '<span class="badge badge-success">connected</span>');
      if (st.last_test_at) {
        statusCell += '<div style="font-size:.72rem;color:var(--text-muted)">tested ' +
          escapeHtml(new Date(st.last_test_at).toLocaleString()) + '</div>';
      }
      if (st.error_message) {
        statusCell += '<div style="font-size:.72rem;color:var(--warning,#f0ad4e)">' + escapeHtml(st.error_message) + '</div>';
      }
    } else {
      statusCell = '<span class="status-dot disconnected"></span> <span class="badge badge-muted">not connected</span>';
      if (st.status_error) {
        statusCell += '<div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(st.status_error) + '</div>';
      }
    }

    // Platform-level connectors need an admin; tenant-level ones any account owner.
    const canManage = a.access_level === 'admin_tenant' || IC.isAdmin;
    let actions = '';
    if (canManage) {
      actions += '<button class="btn ' + (connected ? 'btn-secondary' : 'btn-primary') + ' btn-xs" data-ic="connect" data-slug="' +
        escapeHtmlAttr(a.slug) + '">' + (connected ? 'Reconfigure' : 'Connect') + '</button>';
      if (connected) {
        actions += ' <button class="btn btn-ghost btn-xs" data-ic="disconnect" data-slug="' +
          escapeHtmlAttr(a.slug) + '">Disconnect</button>';
      }
      // The sync half of this contract: pull/push/history were registered with no caller. They are
      // offered on EVERY connector — History reads this account's own sync log and needs no
      // credential, and Sync surfaces the API's refusal ("No active connection for '<slug>'") as a
      // message instead of hiding the feature until a credential exists.
      actions += '<div style="margin-top:4px">' +
        '<button class="btn btn-secondary btn-xs" data-ic="sync" data-slug="' +
        escapeHtmlAttr(a.slug) + '">Sync</button> ' +
        '<button class="btn btn-ghost btn-xs" data-ic="history" data-slug="' +
        escapeHtmlAttr(a.slug) + '">History</button></div>';
    } else {
      actions += '<span style="font-size:.72rem;color:var(--text-muted)">platform-admin connection</span>';
    }

    return [
      '<strong>' + escapeHtml(a.name) + '</strong>' +
        '<div style="font-size:.74rem;color:var(--text-muted);max-width:360px">' + escapeHtml(a.description || '') + '</div>',
      escapeHtml(access),
      statusCell,
      actions
    ];
  });

  el.innerHTML = card('📥 Lead capture apps &rarr; CoreSwift',
    '<p style="color:var(--text-secondary);margin:0">Each of these apps captures leads. Connect it and its captured leads flow <strong>into this account</strong> — ' +
    'CoreSwift is the single home for them, so you work every lead here instead of in six places. ' +
    'Credentials are stored per account (never as a platform-wide default) and the connection is only saved after a live test passes.</p>') +
    dataTable(['App', 'Credentials', 'Status', ''], rows,
      IC.apps.length ? 'No connectors registered.' : 'No native connectors are registered on this platform yet.');

  icBind(el);
}

function icOpenConnect(slug) {
  const a = IC.apps.find(x => x.slug === slug);
  if (!a) return;
  const fields = (a.auth_fields && a.auth_fields.length) ? a.auth_fields : ['api_key'];
  const st = IC.status[slug] || {};
  const sister = IC_SISTERS.find(s => s.slug === slug);

  let body = '<p style="color:var(--text-secondary);margin-bottom:14px">' + escapeHtml(a.description || '') + '</p>';
  if (sister) {
    body += '<p style="color:var(--text-secondary);margin-bottom:14px">Direction in CoreSwift is <strong>inbound</strong>: once live, ' +
      escapeHtml(sister.name) + ' pushes its captured leads into this account.</p>';
  }
  fields.forEach(f => {
    const secret = /key|secret|token|password/i.test(f);
    const def = f === 'base_url' ? ((st.config && st.config.base_url) || IC_BASE_DEFAULT[slug] || '') : '';
    body += '<div class="form-group"><label>' + escapeHtml(IC_FIELD_LABEL[f] || f) + '</label>' +
      '<input type="' + (secret ? 'password' : 'text') + '" id="icF_' + escapeHtmlAttr(f) + '" value="' + escapeHtmlAttr(def) + '" autocomplete="off">' +
      (IC_FIELD_HINT[f] ? '<span class="form-hint">' + escapeHtml(IC_FIELD_HINT[f]) + '</span>' : '') +
      '</div>';
  });
  body += '<p class="form-hint">Connecting runs a live test first — a bad key or URL is reported here and nothing is stored.</p>';

  showModal('Connect ' + escapeHtml(a.name), body,
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-secondary" id="icTestBtn">Test only</button>' +
    '<button class="btn btn-primary" id="icConnectBtn">Test &amp; connect</button>');

  const readCreds = () => {
    const c = {};
    fields.forEach(f => {
      const el = document.getElementById('icF_' + f);
      c[f] = el ? el.value.trim() : '';
    });
    return c;
  };
  const tb = document.getElementById('icTestBtn');
  if (tb) tb.addEventListener('click', () => icTestCreds(slug, readCreds(), tb));
  const cb = document.getElementById('icConnectBtn');
  if (cb) cb.addEventListener('click', () => icConnect(slug, readCreds(), cb));
}

async function icTestCreds(slug, credentials, btn) {
  if (btn) btn.disabled = true;
  try {
    const r = await API.post('/native/apps/' + encodeURIComponent(slug) + '/test', { credentials: credentials });
    if (r && r.success) toast((r.app_name || slug) + ': ' + r.message, 'success');
    else toast('Test failed: ' + ((r && r.message) || 'no response'), 'error');
  } catch (e) {
    toast('Test failed: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function icConnect(slug, credentials, btn) {
  if (btn) btn.disabled = true;
  try {
    const r = await API.post('/native/apps/' + encodeURIComponent(slug) + '/connect', { credentials: credentials });
    closeModal();
    toast((r && r.message) || (slug + ' connected'), 'success');
    await icLoadApps();
    if (slug === 'incentiveswift' && typeof icLoadIncentiveSwift === 'function') icLoadIncentiveSwift();
  } catch (e) {
    toast('Could not connect: ' + e.message, 'error');
    if (btn) btn.disabled = false;
  }
}

async function icDisconnectApp(slug) {
  if (!confirmThen('Disconnect ' + slug + '? Its stored credentials are deleted and its leads stop flowing in.')) return;
  try {
    await API.post('/native/apps/' + encodeURIComponent(slug) + '/disconnect', {});
    toast(slug + ' disconnected', 'success');
    await icLoadApps();
  } catch (e) {
    toast('Could not disconnect: ' + e.message, 'error');
  }
}

// ── Provider keys: BYOK, per account ──
async function icLoadProviders() {
  const wrap = document.getElementById('icProviderWrap');
  if (!wrap) return;
  let providers = [], keys = {};
  try {
    const res = await Promise.all([API.get('/available-providers'), API.get('/provider-keys'),
                                   API.get('/ai/usage').catch(() => null),
                                   API.get('/payment-processors').catch(() => null)]);
    providers = (res[0] && res[0].items) || [];
    ((res[1] && res[1].items) || []).forEach(k => { keys[k.provider] = k; });
    IC.aiUsage = res[2] || null;
    // The three processor slots and which one checkout uses (kanban t_4241f51d). This is a SETTING,
    // not a deploy: the active one can be switched here at any time.
    IC.payment = res[3] || null;
  } catch (e) {
    wrap.innerHTML = icErr('Could not load provider keys', e.message);
    return;
  }
  IC.providers = providers;
  IC.keys = keys;
  icRenderProviders();
}

// kanban t_046e87b2 closes the loop on t_289bc8b0: the backend now serves the authoritative
// `coming_soon` flag on every catalogue row (GET /available-providers) and refuses a flagged
// provider with 400, so the server is the single source of truth and no bridge list is needed.
// A row with `coming_soon: true` renders as a non-interactive Coming Soon card.
const csIsComingSoon = (p) => !!p && p.coming_soon === true;

function icRenderProviders() {
  const el = document.getElementById('icProviderWrap');
  if (!el) return;
  let html = card('🔑 Provider keys (BYOK — stored on this account only)',
    '<p style="color:var(--text-secondary);margin:0">Keys your own features call. Stored per account; nothing here is a platform-wide default ' +
    'and a saved key is never shown back in full.</p>');

  // WHAT THE AI HAS COST — and with whose key. An empty table used to read as "the AI is free" when the
  // truth was "the AI is off"; this says which.
  const u = IC.aiUsage;
  if (u) {
    const running = u.ai_running
      ? '<span class="provider-status"><span class="status-dot connected"></span> running</span>'
      : '<span class="provider-status"><span class="status-dot disconnected"></span> off</span>';
    let body = '<p style="color:var(--text-secondary);margin:0 0 10px">Last ' +
      escapeHtml(String(u.window_days || 30)) + ' days, this account. ' + running + '</p>';
    if (!u.ai_running) {
      body += '<p style="color:var(--text-secondary);margin:0">No AI key is set on this account and the ' +
        'platform has none configured, so every AI feature is switched off rather than silently doing nothing. ' +
        'Add a key below to turn it on.</p>';
    } else if (!(u.providers || []).length) {
      body += '<p style="color:var(--text-secondary);margin:0">Nothing has called a model in the last ' +
        escapeHtml(String(u.window_days || 30)) + ' days.</p>';
    } else {
      body += '<div style="display:grid;gap:6px">';
      (u.providers || []).forEach(r => {
        body += '<div style="display:flex;justify-content:space-between;gap:10px;font-size:.8rem">' +
          '<span>' + escapeHtml(r.provider) + '</span>' +
          '<span style="color:var(--text-secondary)">' + escapeHtml(String(r.calls)) + ' call(s) · ' +
          escapeHtml(String((r.tokens_in || 0) + (r.tokens_out || 0))) + ' tokens' +
          (r.calls_on_platform_key ? ' · ' + escapeHtml(String(r.calls_on_platform_key)) + ' on the platform key' : '') +
          '</span></div>';
      });
      body += '</div>';
      const recent = (u.recent || []).slice(0, 5);
      if (recent.length) {
        body += '<div style="margin-top:10px;font-size:.74rem;color:var(--text-muted)">Most recent: ' +
          recent.map(c => escapeHtml(c.feature) + ' → ' + escapeHtml(c.provider) +
            (c.ok ? '' : ' (failed)')).join(' · ') + '</div>';
      }
    }
    html += card('📊 What the AI has cost', body);
  }

  // The processor choice belongs ABOVE the key cards: it is the question an owner asks first
  // ("which one takes the money?"), and it is answered by a setting rather than by editing code.
  html += icPaymentCard();

  if (!IC.providers.length) {
    el.innerHTML = html + '<div class="card"><div class="card-body"><div class="empty-state"><h3>No providers registered</h3>' +
      '<p>The provider catalogue is empty.</p></div></div></div>';
    return;
  }

  html += '<div class="provider-grid">';
  IC.providers.forEach(p => {
    const k = IC.keys[p.key];
    const on = !!(k && k.is_active);
    const icon = IC_PROVIDER_ICON[p.icon] || '🔑';
    // A row no code path in this app can spend (kanban t_289bc8b0): informational card — badge, no
    // key input, no Add/Replace/Remove control, nothing that would store a credential nothing reads.
    if (csIsComingSoon(p)) {
      html += '<div class="provider-card">' +
        '<div class="provider-header">' +
          '<span class="provider-name">' + icon + ' ' + escapeHtml(p.name) + '</span>' +
          '<span class="provider-status coming-soon">Coming Soon</span>' +
        '</div>' +
        '<div class="provider-desc">' + escapeHtml(p.description || '') + '</div>' +
        '<div style="font-size:.74rem;color:var(--text-muted)">Not connectable yet — CoreSwift has no code that reads a ' +
          escapeHtml(p.name) + ' key, so there is nothing to paste one into. Listed so you know it is planned, not missing.' +
        '</div>' +
      '</div>';
      return;
    }
    html += '<div class="provider-card' + (on ? ' connected' : '') + '">' +
      '<div class="provider-header">' +
        '<span class="provider-name">' + icon + ' ' + escapeHtml(p.name) + '</span>' +
        '<span class="provider-status"><span class="status-dot ' + (on ? 'connected' : 'disconnected') + '"></span> ' +
          (k ? (on ? 'Active' : 'Disabled') : 'Not set') + '</span>' +
      '</div>' +
      '<div class="provider-desc">' + escapeHtml(p.description || '') + '</div>' +
      (k ? '<div style="font-size:.74rem;color:var(--text-muted);margin-bottom:8px"><code>' +
            escapeHtml(k.api_key_masked || '') + '</code>' + (k.base_url ? '<br>' + escapeHtml(k.base_url) : '') + '</div>' : '') +
      (k ? '<label style="display:flex;align-items:center;gap:8px;font-size:.78rem;margin-bottom:8px;cursor:pointer">' +
            '<input type="checkbox" style="width:16px;height:16px;cursor:pointer" data-ic-toggle="' + escapeHtmlAttr(p.key) + '"' +
            (on ? ' checked' : '') + '> Enabled for this account</label>' : '') +
      '<button class="btn ' + (k ? 'btn-secondary' : 'btn-primary') + ' btn-sm btn-block" data-ic="provider" data-provider="' +
        escapeHtmlAttr(p.key) + '">' + (k ? 'Replace key' : 'Add key') + '</button>' +
      (k ? '<button class="btn btn-ghost btn-xs btn-block" style="margin-top:6px" data-ic="provider-del" data-provider="' +
            escapeHtmlAttr(p.key) + '">Remove</button>' : '') +
      '</div>';
  });
  html += '</div>';

  el.innerHTML = html;
  icBind(el);
}

// ── Payment processor: THREE slots, ONE active (kanban t_4241f51d) ──
// The owner is choosing between Stripe direct, NMI and Electronic Payments (EPI). Each slot is saved
// beside the other provider keys; exactly ONE is used for checkout; switching is this button, not a
// deploy. "Test connection" never moves money (it reads the account / runs a query).
function icSecretMasks(s) {
  const m = (s && s.secrets_masked) || {};
  const keys = Object.keys(m);
  if (!keys.length) return '';
  return '<br>' + keys.map(k =>
    escapeHtml(k.replace(/_/g, ' ')) + ': <code>' + escapeHtml(m[k]) + '</code>').join(' · ');
}

function icPaymentCard() {
  const p = IC.payment;
  if (!p) return '';
  // GET /api/payment-processors answers its three slots under `items`; accept `slots` too so the
  // console never renders an empty list and a false "none chosen" (measured live 2026-11-30).
  const slots = p.slots || p.items || [];
  const active = slots.find(s => s.provider === p.active);
  let body = '<p style="color:var(--text-secondary);margin:0 0 10px">One processor takes the money; the ' +
    'others stay saved and idle. <strong>Active now: ' + escapeHtml(active ? active.name : 'none chosen') +
    '</strong></p>';
  slots.forEach(s => {
    const on = !!s.active;
    body += '<div style="border:1px solid var(--border);border-radius:8px;padding:10px;margin-bottom:8px' +
        (on ? ';border-color:var(--accent)' : '') + '">' +
      '<div style="display:flex;justify-content:space-between;gap:8px;align-items:center">' +
        '<strong>' + escapeHtml(s.name) + '</strong>' +
        '<span class="provider-status"><span class="status-dot ' + (s.configured ? 'connected' : 'disconnected') +
          '"></span> ' + (s.configured ? 'Configured' : 'Not configured') + (on ? ' · in use' : '') + '</span>' +
      '</div>' +
      '<div style="font-size:.74rem;color:var(--text-muted);margin:4px 0 8px">' +
        (s.configured ? '<code>' + escapeHtml(s.api_key_masked || '') + '</code>' + icSecretMasks(s)
                      : 'No keys saved yet.') +
      '</div>' +
      (s.configured ? '<div style="font-size:.72rem;color:var(--text-muted);margin-bottom:6px;word-break:break-all">' +
        'Webhook address: <code>' + escapeHtml(s.webhook_url || '') + '</code></div>' : '') +
      '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<button class="btn ' + (s.configured ? 'btn-secondary' : 'btn-primary') + ' btn-xs" data-ic="provider" ' +
          'data-provider="' + escapeHtmlAttr(s.provider) + '">' + (s.configured ? 'Replace keys' : 'Set up keys') + '</button>' +
        (s.configured ? '<button class="btn btn-ghost btn-xs" data-ic="pp-test" data-provider="' +
          escapeHtmlAttr(s.provider) + '">Test connection</button>' : '') +
        (s.configured && !on ? '<button class="btn btn-primary btn-xs" data-ic="pp-active" data-provider="' +
          escapeHtmlAttr(s.provider) + '">Use for checkout</button>' : '') +
      '</div>' +
    '</div>';
  });
  body += '<p style="font-size:.74rem;color:var(--text-muted);margin:0">A test connection never moves money. ' +
    'An unsigned webhook is refused, and an event from a processor that is not active is refused too.</p>';
  return card('💳 Payment processor', body);
}

async function icTestProcessor(provider) {
  toast('Testing ' + provider + ' — no money moves…', 'info');
  try {
    const r = await API.post('/payment-processors/' + encodeURIComponent(provider) + '/test', {});
    showModal('Test connection: ' + escapeHtml(provider),
      '<p style="margin:0;font-size:.9rem">' + escapeHtml(r.message || 'No answer from the provider.') + '</p>' +
      (r.detail ? '<p style="font-size:.72rem;color:var(--text-muted);margin-top:8px;word-break:break-word">' +
        escapeHtml(r.detail) + '</p>' : ''),
      '<button class="btn btn-primary" onclick="closeModal()">Close</button>');
  } catch (e) {
    toast('Test failed: ' + e.message, 'error');
  }
}

async function icSetActiveProcessor(provider) {
  try {
    await API.put('/payment-processors', { provider: provider });
    toast(provider + ' is now used for checkout', 'success');
  } catch (e) {
    toast('Could not switch: ' + e.message, 'error');
  }
  await icLoadProviders();
}

function icOpenProvider(pkey) {
  const p = IC.providers.find(x => x.key === pkey);
  if (!p) return;
  const existing = IC.keys[pkey];
  let body = '<p style="color:var(--text-secondary);margin-bottom:14px">' + escapeHtml(p.description || '') + '</p>' +
    '<div class="form-group"><label>API Key</label>' +
    '<input type="password" id="icPk_api_key" placeholder="paste your ' + escapeHtmlAttr(p.name) + ' key" autocomplete="off"></div>';
  if (p.requires_base_url) {
    body += '<div class="form-group"><label>Base URL</label>' +
      '<input type="text" id="icPk_base_url" value="' + escapeHtmlAttr((existing && existing.base_url) || '') + '" autocomplete="off">' +
      '<span class="form-hint">' + escapeHtml(IC_FIELD_HINT.base_url) + '</span></div>';
  }
  // The catalogue can require companion fields beside the secret (`requires_metadata`).
  // google_calendar asks for `client_id`; before this, the slot existed in the catalogue but no
  // shipped surface could ever fill it — the same "a customer cannot configure this" defect as an
  // env-var-only key.
  (p.requires_metadata || []).forEach(f => {
    const cur = (existing && existing.metadata && existing.metadata[f]) || '';
    body += '<div class="form-group"><label>' + escapeHtml(f) + '</label>' +
      '<input type="text" id="icPkMeta_' + escapeHtmlAttr(f) + '" value="' + escapeHtmlAttr(cur) + '" autocomplete="off">' +
      '<span class="form-hint">' + escapeHtml(IC_FIELD_HINT[f] || ('Required by ' + p.name + ' alongside the key.')) + '</span></div>';
  });
  // The companions that are CREDENTIALS (kanban t_4241f51d): a password input each, sealed server-side,
  // and shown only as a mask. Leaving one blank keeps the value already stored.
  (p.requires_secrets || []).forEach(f => {
    const masked = (existing && existing.secrets_masked && existing.secrets_masked[f]) || '';
    body += '<div class="form-group"><label>' + escapeHtml(IC_FIELD_LABEL[f] || f.replace(/_/g, ' ')) + '</label>' +
      '<input type="password" id="icPkSecret_' + escapeHtmlAttr(f) + '" autocomplete="off" placeholder="' +
        escapeHtmlAttr(masked ? ('saved: ' + masked + ' — leave blank to keep') : ('paste ' + f.replace(/_/g, ' '))) + '">' +
      '<span class="form-hint">' + escapeHtml(IC_FIELD_HINT[f] || ('Stored sealed with your other ' + p.name + ' credentials; never shown back in full.')) + '</span></div>';
  });
  body += '<p class="form-hint">Stored on this account only. ' +
    (existing ? 'Saving replaces the current key immediately. ' : '') +
    'The full key is never shown again after saving.</p>';

  showModal((existing ? 'Replace ' : 'Add ') + escapeHtml(p.name) + ' key', body,
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="icPkSave">Save key</button>');

  const btn = document.getElementById('icPkSave');
  if (btn) btn.addEventListener('click', () => icSaveProvider(pkey));
}

async function icSaveProvider(pkey) {
  const keyEl = document.getElementById('icPk_api_key');
  const baseEl = document.getElementById('icPk_base_url');
  const apiKey = keyEl ? keyEl.value.trim() : '';
  if (!apiKey) { toast('Enter the API key', 'error'); return; }
  const btn = document.getElementById('icPkSave');
  if (btn) btn.disabled = true;
  const payload = { provider: pkey, api_key: apiKey, is_active: true };
  if (baseEl && baseEl.value.trim()) payload.base_url = baseEl.value.trim();
  const prov = IC.providers.find(x => x.key === pkey) || {};
  const required = (prov.requires_metadata || []);
  const meta = {};
  required.forEach(f => {
    const el = document.getElementById('icPkMeta_' + f);
    if (el && el.value.trim()) meta[f] = el.value.trim();
  });
  if (Object.keys(meta).length) payload.metadata = meta;
  const secretFields = (prov.requires_secrets || []);
  const secrets = {};
  secretFields.forEach(f => {
    const el = document.getElementById('icPkSecret_' + f);
    if (el && el.value.trim()) secrets[f] = el.value.trim();
  });
  if (Object.keys(secrets).length) payload.secrets = secrets;
  const missing = required.filter(f => !meta[f]);
  try {
    await API.post('/provider-keys', payload);
    closeModal();
    toast(missing.length
      ? 'Key saved, but ' + missing.join(', ') + ' is still empty — the provider will refuse until it is filled'
      : 'Key saved for this account', missing.length ? 'info' : 'success');
    await icLoadProviders();
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
    if (btn) btn.disabled = false;
  }
}

async function icToggleProvider(pkey, on) {
  try {
    await API.patch('/provider-keys/' + encodeURIComponent(pkey), { is_active: !!on });
    toast(pkey + (on ? ' enabled' : ' disabled') + ' for this account', 'success');
  } catch (e) {
    toast('Could not save: ' + e.message, 'error');
  }
  await icLoadProviders();
}

async function icDeleteProvider(pkey) {
  if (!confirmThen('Remove the ' + pkey + ' key? Any app or workflow already using it stops working straight away.')) return;
  try {
    await API.del('/provider-keys/' + encodeURIComponent(pkey));
    toast(pkey + ' key removed', 'success');
    await icLoadProviders();
  } catch (e) {
    toast('Could not remove: ' + e.message, 'error');
  }
}

// ── Lead sources + lead-delivery keys (live from /api/integration-center/overview) ──
// Lead-source status is computed from the contacts table, not from "is the app
// connected": an app that has never delivered a lead reads as "never received" and an
// unrecognized source_app shows up as its own row instead of being silently dropped.
const IC_SISTER_SLUG = {
  funnelswift: 'funnelswift',
  incentiveswift: null,
  adaswift: 'adaswift',
  workflowswift: 'workflowswift',
  missedcallrespondr: 'missedcall-responder',
  multidirectory: 'multi-directory',
  'funnel-swift-mobile': null
};

async function icLoadOverview() {
  try {
    IC.overview = await API.get('/integration-center/overview');
  } catch (e) {
    IC.overview = { error: e.message };
  }
  icRenderLeadSources();
  icRenderKeys();
}

function icFmtDate(v) { return v ? new Date(v).toLocaleString() : '—'; }

function icRenderLeadSources() {
  const el = document.getElementById('icLeadSourcesWrap');
  if (!el) return;
  const o = IC.overview || {};
  if (o.error) { el.innerHTML = icErr('Could not load lead sources', o.error); return; }
  const sec = o.lead_sources || {};
  const items = sec.items || [];
  const feeding = items.filter(i => i.status === 'feeding').length;
  const rows = items.map(i => [
    '<strong>' + escapeHtml(i.name || i.key) + '</strong><div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(i.key) +
      (i.unrecognized ? ' <span class="badge badge-muted">unrecognized</span>' : '') + '</div>',
    i.status === 'feeding' ? '<span class="badge badge-success">feeding</span>'
      : (i.status === 'idle' ? '<span class="badge badge-muted">idle</span>' : '<span class="badge badge-muted">never received</span>'),
    String(i.leads_30d || 0),
    String(i.leads_total || 0),
    escapeHtml(icFmtDate(i.last_lead_at))
  ]);
  let html = card('📥 Lead sources — what is feeding this CRM',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Capture apps deliver their leads here with a <code>csk_…</code> key: ' +
    '<code>POST ' + escapeHtml(sec.push_endpoint || '/api/external/contacts') + '</code>, header <code>' +
    escapeHtml(sec.auth || 'Authorization: Bearer csk_…') + '</code>. Status is live from the contacts table — <strong>' +
    feeding + '</strong> of ' + items.length + ' capture apps delivered in the last 30 days.</p>');
  html += dataTable(['Capture app', 'Status', 'Leads 30d', 'Leads total', 'Last lead'], rows,
    'No capture app has delivered a lead yet — create a key below and paste it into the app.');
  // Leads CoreSwift captured through its OWN channels (inbound email, its web form, a booking)
  // are not capture apps (kanban t_6c5be527): the API reports them beside `items`, never as an
  // "Unrecognized source" row. Shown here so no lead count disappears from the screen.
  const chans = sec.channels || [];
  const unattr = (sec.unattributed || {}).leads_total || 0;
  if (chans.length || unattr > 0) {
    const bits = chans.map(c => escapeHtml(c.label) + ' ' + String(c.leads_total || 0));
    if (unattr > 0) bits.push('no source recorded ' + unattr);
    html += '<p style="color:var(--text-secondary);margin:10px 0 0" data-ops="ic-own-channels">' +
      'Captured directly in CoreSwift, not by a capture app: <strong>' + bits.join(' · ') + '</strong>' +
      ' — these leads carry a channel, so they are counted here instead of the capture-app table.</p>';
  }
  el.innerHTML = html;
}

// ONE vocabulary for a key's role, shared by the Integration Center list, the once-shown card and
// the MCP page. The API answers `account` | `read_only` (src/personal_api_keys.rs::ROLE_*); the
// customer-facing words are the same ones the create control offers.
function icKeyRoleIsReadOnly(role) { return role === 'read_only'; }
// A key that may read and write but never delete (src/personal_api_keys.rs::ROLE_READ_WRITE_NO_DELETE).
// The API enforces it at the credential — the MCP door does not even list a delete tool for it and
// refuses a delete through the forwarding tool — so this label DESCRIBES the key, it is not the control.
function icKeyRoleCannotDelete(role) { return role === 'read_write_no_delete'; }
function icKeyRoleBadge(role) {
  if (icKeyRoleIsReadOnly(role)) return '<span class="badge badge-warning" style="white-space:nowrap" title="Reads only — cannot create or change anything">read-only</span>';
  if (icKeyRoleCannotDelete(role)) return '<span class="badge badge-muted" style="white-space:nowrap" title="Reads and writes inside this account, but cannot delete anything">read + write, no delete</span>';
  return '<span class="badge badge-muted" style="white-space:nowrap" title="Reads and writes inside this account">read + write</span>';
}
function icKeyRoleDetail(role) {
  if (icKeyRoleIsReadOnly(role)) return 'it can read this account and cannot create or change anything; every make-or-change call is refused and writes nothing.';
  if (icKeyRoleCannotDelete(role)) return 'it can read and change this account, but every delete is refused at the key itself — it cannot remove a contact, a record or an object.';
  return 'it can read and change this account.';
}
function icKeyRoleLabel(role) {
  if (icKeyRoleIsReadOnly(role)) return 'Read-only';
  if (icKeyRoleCannotDelete(role)) return 'Read and write, no delete';
  return 'Read and write (account)';
}

function icRenderKeys() {
  const el = document.getElementById('icKeysWrap');
  if (!el) return;
  const o = IC.overview || {};
  if (o.error) { el.innerHTML = icErr('Could not load API keys', o.error); return; }
  const items = (o.personal_keys && o.personal_keys.items) || [];
  const active = items.filter(k => k.is_active).length;
  const rows = items.map(k => [
    '<strong>' + escapeHtml(k.name || 'default') + '</strong>',
    '<code>' + escapeHtml(k.prefix || '') + '…</code>',
    icKeyRoleBadge(k.role),
    k.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">revoked</span>',
    escapeHtml(icFmtDate(k.last_used_at)),
    escapeHtml(icFmtDate(k.created_at)),
    (k.is_active
      ? (k.recoverable
          ? '<button class="btn btn-ghost btn-xs" onclick="icViewKey(\'' + escapeHtmlAttr(k.id) + '\')">View</button> ' +
            '<button class="btn btn-ghost btn-xs" onclick="icCopyKey(\'' + escapeHtmlAttr(k.id) + '\')">Copy</button> '
          : '<button class="btn btn-ghost btn-xs" title="Created before keys were stored recoverably — regenerate to get a key you can view" onclick="icRotateKey(\'' + escapeHtmlAttr(k.id) + '\')">Regenerate to view</button> ')
      : '') +
    '<button class="btn btn-ghost btn-xs" onclick="icRotateKey(\'' + escapeHtmlAttr(k.id) + '\')">Regenerate</button> ' +
    '<button class="btn btn-ghost btn-xs" onclick="icRevokeKey(\'' + escapeHtmlAttr(k.id) + '\')">Revoke</button>'
  ]);
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">A key is this account&#39;s identity: a capture app uses one to deliver leads in, and an AI/MCP client uses one to read this account. ' +
    'A <strong>read + write</strong> key can read and change this account; a <strong>read + write, no delete</strong> key can do the same except delete — every delete is refused at the key itself; a <strong>read-only</strong> key can only read — every make-or-change call through it is refused with a sentence and writes nothing. ' +
    'The key itself stays retrievable: press <strong>View</strong> to see it and copy it again at any time — one click, and the view is recorded. <strong>' + active + '</strong> active of ' + items.length + ' total.</p>' +
    dataTable(['Name', 'Prefix', 'Role', 'Status', 'Last used', 'Created', ''], rows,
      'No keys yet — create one and paste it into a capture app\'s CoreSwift integration, or into an AI client.');
  const footer = '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
    '<div class="form-group" style="margin:0"><label for="icNewKeyName">Name (optional)</label>' +
      '<input id="icNewKeyName" placeholder="e.g. Claude desktop" style="width:170px"></div>' +
    '<div class="form-group" style="margin:0"><label for="icNewKeyRole">Role</label>' +
      '<select id="icNewKeyRole" style="width:270px;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)">' +
        '<option value="workspace">Read and write (account)</option>' +
        '<option value="read_write_no_delete">Read and write — cannot delete</option>' +
        '<option value="read_only">Read-only — cannot create or change anything</option>' +
      '</select></div>' +
    '<button class="btn btn-primary btn-sm" onclick="icCreateKey()">+ Create API key</button>' +
    '</div>';
  el.innerHTML = card('🔑 API keys (csk_…)', body, footer);
}

async function icCreateKey() {
  // The role picker lives in the Integration Center card; the MCP page also calls this when the
  // account has no key yet, and there the default (a read-write account key) is the right answer.
  const roleEl = document.getElementById('icNewKeyRole');
  const nameEl = document.getElementById('icNewKeyName');
  const role = (roleEl && roleEl.value) || 'workspace';
  if (role !== 'workspace' && role !== 'read_only' && role !== 'read_write_no_delete') { toast('Choose a key role', 'error'); return; }
  const fallback = icKeyRoleIsReadOnly(role) ? 'Read-only key' : (icKeyRoleCannotDelete(role) ? 'No-delete key' : 'Account key');
  const name = ((nameEl && nameEl.value) || '').trim() || fallback;
  try {
    const d = await API.post('/personal-api-keys', { name: name, role: role });
    await icShowKeyOnce(d, 'Key created');
  } catch (e) {
    toast('Could not create key: ' + e.message, 'error');
  }
}

async function icRotateKey(id) {
  // The API keeps the key's ROLE across a rotation (src/personal_api_keys.rs::rotate_key mints with
  // the role the row already carries), so say it here instead of leaving the customer to guess
  // whether regenerating a read-only key hands back a credential that can suddenly write.
  if (!confirmThen('Regenerate this key? It keeps its role, and the current key stops working immediately, so anything you have already wired up with it stops until you paste the new one in. You can copy the new key from this screen.')) return;
  try {
    const d = await API.post('/personal-api-keys/' + encodeURIComponent(id) + '/rotate', {});
    await icShowKeyOnce(d, 'Key regenerated');
  } catch (e) {
    toast('Could not rotate: ' + e.message, 'error');
  }
}

async function icRevokeKey(id) {
  if (!confirmThen('Revoke this key? Any app still using it stops delivering leads.')) return;
  try {
    await API.del('/personal-api-keys/' + encodeURIComponent(id));
    toast('Key revoked', 'success');
    await icLoadOverview();
  } catch (e) {
    toast('Could not revoke: ' + e.message, 'error');
  }
}

async function icShowKeyOnce(d, title) {
  const role = d && d.role;
  icShowKeyCard(title, d && d.key, d && d.prefix,
    (icKeyRoleIsReadOnly(role)
      ? 'Paste this into the app or AI client that should only READ this account. It is a read-only key, so every make-or-change call through it is refused and writes nothing. '
      : (icKeyRoleCannotDelete(role)
        ? 'Paste this into the app or AI client. It can read and change this account but cannot delete: every delete is refused at the key itself. '
        : 'Paste this into the capture app or AI client. It is a read-and-write key: it can read and change this account. ')) +
    'You can come back and view or copy it again any time — press View, one click.',
    role);
  await icLoadOverview();
}

// One key modal shared by creation, regeneration and View: the value is a readonly input (selectable
// if the clipboard API is unavailable) plus a one-click Copy button, and the key's ROLE is named so
// the person can see what they are holding.
function icShowKeyCard(title, key, prefix, blurb, role) {
  showModal(escapeHtml(title),
    '<p style="margin:0 0 8px">' + escapeHtml(blurb) + '</p>' +
    '<p style="margin:0 0 8px" id="icNewKeyRoleLine">Role: <strong>' + icKeyRoleLabel(role) + '</strong> — ' +
      escapeHtml(icKeyRoleDetail(role)) + '</p>' +
    '<div class="form-group"><label>Key</label><input id="icNewKey" readonly value="' + escapeHtmlAttr(key || '') + '"></div>' +
    '<div style="font-size:.75rem;color:var(--text-muted)">Prefix ' + escapeHtml(prefix || '') + '</div>',
    '<button class="btn btn-secondary" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary" onclick="icCopyShownKey()">Copy key</button>');
  const inp = document.getElementById('icNewKey');
  if (inp) { inp.focus(); inp.select(); }
}

function icCopyShownKey() {
  const inp = document.getElementById('icNewKey');
  const s = inp ? String(inp.value || '') : '';
  if (!s) { toast('Nothing to copy', 'error'); return; }
  const fallback = function () {
    inp.focus(); inp.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch (e) { ok = false; }
    return ok;
  };
  // Never echo the secret: `tlCopyUrl` toasts the payload it copied, which is right for a link and
  // wrong for a credential.
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(s).then(function () { toast('Key copied', 'success'); },
      function () { toast(fallback() ? 'Key copied' : 'Could not copy — select the key and copy it', fallback() ? 'success' : 'error'); });
  } else {
    toast(fallback() ? 'Key copied' : 'Could not copy — select the key and copy it', fallback() ? 'success' : 'error');
  }
}

// Copy = fetch the sealed value (the SAME session-only POST reveal View uses) and write it straight
// to the clipboard WITHOUT rendering it (plan §6 rule 2). The secret never reaches the modal, a
// <code> element or any other part of the DOM — only the toast is painted.
async function icCopyKey(id) {
  try {
    const d = await API.post('/personal-api-keys/' + encodeURIComponent(id) + '/reveal', {});
    const s = d && d.key ? String(d.key) : '';
    if (!s) { toast('Could not copy the key: the server returned no key', 'error'); return; }
    const done = function (ok) {
      toast(ok ? 'Key copied' : 'Could not copy — press View and copy it from the box', ok ? 'success' : 'error');
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(s).then(function () { done(true); }, function () { done(false); });
    } else {
      done(false);
    }
  } catch (e) {
    toast('Could not copy the key: ' + e.message, 'error');
  }
}

// View = show the SAME stored key, in ONE CLICK (plan §6.2 / kanban t_76d82f06). The console session
// is the whole credential: the server takes no password and no body, opens the sealed copy and
// records the view. Repeatable: nothing is consumed.
async function icViewKey(id) {
  try {
    const d = await API.post('/personal-api-keys/' + encodeURIComponent(id) + '/reveal', {});
    if (!d || !d.key) { toast('Could not show key: the server returned no key', 'error'); return; }
    icShowKeyCard('Your API key', d && d.key, d && d.prefix, 'This is the same key as before — nothing was replaced, and this view is recorded.', d && d.role);
  } catch (e) {
    toast('Could not show key: ' + e.message, 'error');
  }
}

// ── Sister products as upgrade paths ──
// Prefer the hub's own list (GET /integration-center/overview → cross_sell: one entry +
// CTA per capture app, including IncentiveSwift and FunnelSwift Mobile which the static
// fallback never knew about). IC_SISTERS stays only as the offline fallback.
function icUpgradePaths() {
  const cs = IC.overview && IC.overview.cross_sell;
  if (Array.isArray(cs) && cs.length) {
    return cs.map(s => ({
      slug: IC_SISTER_SLUG[s.key] || s.key,
      key: s.key,
      name: s.name,
      url: s.url,
      pitch: s.cta || s.description
    }));
  }
  return IC_SISTERS.map(s => ({ slug: s.slug, key: s.slug, name: s.name, url: s.url, pitch: s.pitch }));
}

function icRenderUpgradePaths() {
  const el = document.getElementById('icUpgradeWrap');
  if (!el) return;
  let html = card('🚀 Sister products (upgrade paths)',
    '<p style="color:var(--text-secondary);margin:0">These products feed CoreSwift. A client who already runs one of them is the natural ' +
    'cross-sell — connect the app above and its captured leads land here as contacts.</p>');
  html += '<div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(250px,1fr));gap:16px">';
  icUpgradePaths().forEach(s => {
    const st = IC.status[s.slug];
    const isConnected = !!(st && st.connected);
    html += '<div class="card"><div class="card-body">' +
      '<div style="display:flex;justify-content:space-between;align-items:center;gap:8px">' +
        '<strong>' + escapeHtml(s.name) + '</strong>' +
        (isConnected ? '<span class="badge badge-success">connected</span>' : '<span class="badge badge-muted">not connected</span>') +
      '</div>' +
      '<p style="color:var(--text-secondary);font-size:.82rem;margin:8px 0 12px">' + escapeHtml(s.pitch) + '</p>' +
      '<a class="btn btn-secondary btn-sm btn-block" href="' + escapeHtmlAttr(s.url) + '" target="_blank" rel="noopener">Open ' +
        escapeHtml(s.name) + ' ↗</a>' +
      (isConnected ? '' : '<div style="font-size:.72rem;color:var(--text-muted);margin-top:8px">Connect it above to pull its leads into CoreSwift.</div>') +
      '</div></div>';
  });
  html += '</div>';
  if (IC.isAdmin) {
    html += '<p style="color:var(--text-secondary);margin-top:14px">Need more integrations than this plan allows? ' +
      '<a href="#" onclick="switchTab(\'features-plans\');return false">Open Features &amp; Plans</a> to see what this account is entitled to.</p>';
  }
  el.innerHTML = html;
}
// ── Webhooks: outbound endpoints, driven by the account's own token (kanban t_c6049ec8) ──────
// The API is REAL and this screen is its only console surface: GET/POST/PATCH/DELETE
// /api/integrations/webhooks (src/integrations/handlers.rs), Enterprise-only via the plan module
// `webhooks`. Two behaviours the rest of the shell's API.call cannot give this panel:
//   * a 402 on the SAVE arm matters as much as on the read: this screen re-renders the refusal
//     (marked `locked`) instead of only toasting it, and it reads the refusal's own sentence.
//   * the gate answers "Outbound webhooks is not available on your current plan. Upgrade to access it."
// So it does its own fetch through whCall and marks the refusal `locked`. Every write below still
// goes to the real route — nothing here fabricates a row.
let WH_ROWS = [];

async function whCall(method, path, body) {
  const headers = { 'Content-Type': 'application/json' };
  if (STATE.token) headers['Authorization'] = 'Bearer ' + STATE.token;
  const opts = { method: method, headers: headers };
  if (body) opts.body = JSON.stringify(body);
  const res = await fetch('/api' + path, opts);
  let data = null;
  try { data = await res.json(); } catch (_) {}
  if (res.status === 401) { logout(true); throw new Error('Session expired'); }
  const pick = data ? [data.error, data.message, data.detail].find(function (v) {
    return typeof v === 'string' && v.trim();
  }) : null;
  if (res.status === 402) {
    showUpgradeBanner();
    const err = new Error(pick || 'Payment required');
    err.locked = true;          // the plan gate, not a failure to load
    // The locked pane must not keep offering "+ Add Endpoint" (the same rule API.call applies).
    hideLockedPaneActions(pick || '');
    throw err;
  }
  if (!res.ok) throw new Error(pick || ('HTTP ' + res.status));
  return data;
}

async function loadWebhooksTab() {
  const el = document.getElementById('whTable');
  if (!el) return;
  try {
    const rows = famList(await whCall('GET', '/integrations/webhooks'), 'webhooks');
    WH_ROWS = rows;
    if (!rows.length) {
      el.innerHTML = card('Endpoints', '<div class="empty-state"><div class="empty-icon">🔗</div>' +
        '<h3>No endpoints yet</h3>' +
        '<p>Add an endpoint and CoreSwift POSTs each event you subscribe it to. Leave the event list ' +
        'empty to receive every event.</p></div>', '');
      return;
    }
    const trs = rows.map(function (w) {
      const events = (w.events && w.events.length)
        ? w.events.map(function (e) { return escapeHtml(String(e)); }).join(', ')
        : '<em>all events</em>';
      const active = w.is_active === true;
      return [
        '<strong>' + escapeHtml(String(w.name || '')) + '</strong>',
        '<span style="word-break:break-all">' + escapeHtml(String(w.url || '')) + '</span>',
        events,
        active ? '<span class="badge badge-success">Active</span>' : '<span class="badge badge-muted">Paused</span>',
        w.last_triggered_at ? new Date(w.last_triggered_at).toLocaleString() : '<em>never</em>',
        (typeof w.failure_count === 'number') ? String(w.failure_count) : '0',
        '<button class="btn btn-ghost btn-xs" data-ops="wh-edit" onclick="whOpenForm(\'' + escapeHtmlAttr(String(w.id)) + '\')">Edit</button> ' +
        '<button class="btn btn-ghost btn-xs" data-ops="wh-toggle" onclick="whToggle(\'' + escapeHtmlAttr(String(w.id)) + '\',' + (active ? 'true' : 'false') + ')">' +
          (active ? 'Pause' : 'Activate') + '</button> ' +
        '<button class="btn btn-ghost btn-xs" data-ops="wh-delete" onclick="whDelete(\'' + escapeHtmlAttr(String(w.id)) + '\')">Delete</button>'
      ];
    });
    el.innerHTML = card('Endpoints (' + rows.length + ')',
      dataTable(['Name', 'URL', 'Events', 'Status', 'Last successful delivery', 'Failures', 'Actions'],
        trs, ''), '');
  } catch (e) {
    const msg = String((e && e.message) || e);
    if (e && e.locked) {
      // The sentence below is the server's, verbatim: the plan gate refused the read, so NOTHING is
      // known about this account's endpoints and an empty list would be a lie. No route path and no
      // status code in front of the customer — the server's sentence is already a plain one.
      el.innerHTML = card('Webhooks', '<div class="empty-state"><div class="empty-icon">🔒</div>' +
        '<h3>Outbound webhooks is not included in this plan</h3>' +
        '<p>' + escapeHtml(msg) + '</p>' +
        '<button class="btn btn-secondary" onclick="openUpgradeModal()">View Plans</button></div>');
      return;
    }
    el.innerHTML = card('Webhooks', '<p style="color:var(--text-secondary)">Could not load webhooks: ' +
      escapeHtml(msg) + '</p>');
  }
}

function whOpenForm(id) {
  const w = id ? WH_ROWS.filter(function (r) { return String(r.id) === String(id); })[0] : null;
  const val = function (v) { return escapeHtmlAttr(v === null || v === undefined ? '' : String(v)); };
  const events = (w && w.events) ? w.events.join(', ') : '';
  showModal(id ? 'Edit Webhook Endpoint' : 'Add Webhook Endpoint',
    '<div class="form-group"><label>Name</label>' +
      '<input id="whName" placeholder="Slack Notifier" value="' + val(w && w.name) + '"></div>' +
    '<div class="form-group"><label>URL</label>' +
      '<input id="whUrl" type="url" placeholder="https://example.com/hooks/coreswift" value="' + val(w && w.url) + '"></div>' +
    '<div class="form-group"><label>Events</label>' +
      '<input id="whEvents" placeholder="contact.created, opportunity.won" value="' + val(events) + '">' +
      '<span class="form-hint">Comma-separated event types. Leave empty to receive <em>every</em> event.</span></div>' +
    '<div class="form-group"><label>Signing secret</label>' +
      '<input id="whSecret" placeholder="' + (w && w.has_secret ? 'stored — type a new secret to replace it' : 'optional') + '">' +
      '<span class="form-hint">Sent as X-CoreSwift-Signature (HMAC-SHA256 over &lt;t&gt;.&lt;body&gt;). ' +
      'Leave blank to keep the stored secret — the API only ever returns it masked.</span></div>' +
    '<div class="form-group"><label>Retries on failure (0–10)</label>' +
      '<input id="whRetry" type="number" min="0" max="10" value="' + val(w ? w.retry_count : 3) + '"></div>' +
    '<div class="form-group"><label>Attempt timeout (ms, 1–120000)</label>' +
      '<input id="whTimeout" type="number" min="1" max="120000" value="' + val(w ? w.timeout_ms : 30000) + '"></div>' +
    (id ? '<div class="form-group"><label><input type="checkbox" id="whActive"' + (w && w.is_active ? ' checked' : '') +
      '> Active — an inactive endpoint receives nothing</label></div>' : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="wh-save" onclick="whSave(' + (id ? '\'' + escapeHtmlAttr(String(id)) + '\'' : '') + ')">' +
      (id ? 'Save' : 'Create Endpoint') + '</button>');
}

function whField(id) {
  const el = document.getElementById(id);
  return el ? String(el.value).trim() : '';
}

async function whSave(id) {
  const name = whField('whName');
  const url = whField('whUrl');
  const secret = whField('whSecret');
  const events = whField('whEvents') ? whField('whEvents').split(',').map(function (s) { return s.trim(); }).filter(Boolean) : [];
  const retry = whField('whRetry');
  const timeout = whField('whTimeout');
  const activeEl = document.getElementById('whActive');
  if (!name) { toast('Name is required', 'error'); return; }
  if (!url) { toast('URL is required', 'error'); return; }
  const body = { name: name, url: url, events: events };
  if (secret) body.secret = secret;
  if (retry !== '') body.retry_count = parseInt(retry, 10);
  if (timeout !== '') body.timeout_ms = parseInt(timeout, 10);
  if (id && activeEl) body.is_active = activeEl.checked;
  try {
    if (id) { await whCall('PATCH', '/integrations/webhooks/' + id, body); toast('Endpoint updated', 'success'); }
    else { await whCall('POST', '/integrations/webhooks', body); toast('Endpoint created', 'success'); }
    closeModal();
    loadWebhooksTab();
  } catch (e) {
    toast((id ? 'Update failed: ' : 'Create failed: ') + e.message, 'error');
    if (e && e.locked) { closeModal(); loadWebhooksTab(); }   // render the plan refusal, not just a toast
  }
}

async function whToggle(id, currentlyActive) {
  try {
    await whCall('PATCH', '/integrations/webhooks/' + id, { is_active: !currentlyActive });
    toast(currentlyActive ? 'Endpoint paused' : 'Endpoint activated', 'success');
    loadWebhooksTab();
  } catch (e) {
    if (e && e.locked) { loadWebhooksTab(); return; }
    toast('Could not change status: ' + e.message, 'error');
  }
}

function whDelete(id) {
  if (!confirmThen('Delete this webhook endpoint? CoreSwift stops delivering events to its URL.')) return;
  whCall('DELETE', '/integrations/webhooks/' + id).then(function () {
    toast('Endpoint deleted', 'success');
    loadWebhooksTab();
  }).catch(function (e) {
    if (e && e.locked) { loadWebhooksTab(); return; }
    toast('Delete failed: ' + e.message, 'error');
  });
}

// ---------------------------------------------- INTEGRATION TAG MAPPINGS
// GET/POST /api/integrations/:id/mappings + DELETE /api/integrations/mappings/:id
// (the audited "integrations sweep-probe mappings" family). Rendered inside the
// Integration Center rather than a new tab.
let IM_INTEGRATIONS = [];
let IM_TAGS = [];
let IM_SELECTED = '';
async function loadTagMappings() {
  const el = document.getElementById('icMappingsWrap');
  if (!el) return;
  try {
    IM_INTEGRATIONS = famList(await API.get('/integrations'), 'integrations');
    IM_TAGS = famList(await API.get('/tags'), 'tags');
    if (!IM_INTEGRATIONS.length) {
      el.innerHTML = card('🔁 Tag mappings', '<p style="color:var(--text-secondary);margin:0">No integrations ' +
        'registered for this account yet — create one and its external tag mappings appear here.</p>' +
        '<div id="icMappingsBody"></div>', '');
      return;
    }
    if (!IM_SELECTED || !IM_INTEGRATIONS.some(function (i) { return i.id === IM_SELECTED; })) {
      IM_SELECTED = IM_INTEGRATIONS[0].id;
    }
    el.innerHTML = card('🔁 Tag mappings',
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap;margin-bottom:12px">' +
        '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Integration</label>' +
        '<select id="imIntegration" onchange="imPick(this.value)" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          IM_INTEGRATIONS.map(function (i) {
            return '<option value="' + i.id + '"' + (i.id === IM_SELECTED ? ' selected' : '') + '>' +
              escapeHtml(i.name + ' (' + i.provider + ')') + '</option>';
          }).join('') + '</select></div>' +
        '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Local tag</label>' +
        '<select id="imTag" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          (IM_TAGS.length ? IM_TAGS.slice(0, 300).map(function (t) {
            return '<option value="' + t.id + '">' + escapeHtml(t.name) + '</option>';
          }).join('') : '<option value="">No tags available</option>') + '</select></div>' +
        '<button class="btn btn-primary btn-sm" onclick="imCreateMapping()">+ Map tag</button>' +
      '</div>' +
      '<div id="icMappingsBody"><div class="loading-wrap"><div class="spinner"></div> Loading mappings...</div></div>', '');
    imLoadMappings();
  } catch (e) { famErr(el, 'Tag mappings', e); }
}
function imPick(id) { IM_SELECTED = id; imLoadMappings(); }
async function imLoadMappings() {
  const body = document.getElementById('icMappingsBody');
  if (!body || !IM_SELECTED) return;
  try {
    const maps = famList(await API.get('/integrations/' + IM_SELECTED + '/mappings'), 'mappings');
    body.innerHTML = dataTable(['Local tag', 'External system', 'External id', 'External name', 'Direction', 'Actions'],
      maps.map(function (m) {
        const tag = IM_TAGS.find(function (t) { return t.id === m.tag_id; });
        return [tag ? fh(tag.name) : fh(m.tag_id), fh(m.external_system), fh(m.external_id),
          fh(m.external_name), fh(m.direction),
          '<button class="btn btn-ghost btn-xs" onclick="imDeleteMapping(\'' + m.id + '\')">Delete</button>'];
      }), 'No tag mappings on this integration yet.');
  } catch (e) { famErr(body, 'Tag mappings', e); }
}
function imCreateMapping() {
  const tagId = document.getElementById('imTag') ? document.getElementById('imTag').value : '';
  if (!tagId) { toast('Pick a local tag first', 'error'); return; }
  showModal('Map Tag to External System',
    '<div class="form-group"><label>External system</label><input type="text" id="imSystem" placeholder="funnelswift"></div>' +
    '<div class="form-group"><label>External tag id</label><input type="text" id="imExternalId" placeholder="sp-biz-zh-interested"></div>' +
    '<div class="form-group"><label>External name</label><input type="text" id="imExternalName"></div>' +
    '<div class="form-group"><label>Direction</label><select id="imDirection">' +
      '<option value="bidirectional">Bidirectional</option><option value="inbound">Inbound</option>' +
      '<option value="outbound">Outbound</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="imCreateMappingSubmit(\'' + tagId + '\')">Save</button>');
}
async function imCreateMappingSubmit(tagId) {
  const system = (document.getElementById('imSystem').value || '').trim();
  const extId = (document.getElementById('imExternalId').value || '').trim();
  if (!system || !extId) { toast('External system and id are required', 'error'); return; }
  try {
    await API.post('/integrations/' + IM_SELECTED + '/mappings', {
      tag_id: tagId, external_system: system, external_id: extId,
      external_name: (document.getElementById('imExternalName').value || '').trim() || null,
      direction: document.getElementById('imDirection').value
    });
    closeModal(); toast('Mapping created', 'success'); imLoadMappings();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function imDeleteMapping(id) {
  confirmThen('Delete this data mapping? Fields mapped through it stop syncing.', function () {
    API.del('/integrations/mappings/' + id)
      .then(function () { toast('Mapping deleted', 'success'); imLoadMappings(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

// ── Native connector SYNC — the unfinished half of the connectors contract ─────
// connect/disconnect/test were wired; pull/push/history were registered with no caller. Both
// directions post what the Rust struct requires. (The Ada campaign trigger card was RETIRED
// 2026-10-02, kanban t_434b240b.)
// The Entity choices are the SELECTED connector's OWN declared vocabulary - meta.entities from
// GET /native/apps, the pull list for Pull and the push list for Push. A connector declares
// exactly the names its pull_entity()/push_entity() accept, so this modal can never offer a name
// the connector refuses. It used to offer one hard-coded list to EVERY connector: measured live
// 2026-10-02, every name in that list was refused by all six registered connectors (funnelswift
// alone accepted one of them, on pull). There is no invented fallback - a connector that declares
// nothing renders no options and that direction's button is disabled.
function icSyncEntities(slug, direction) {
  const app = (IC.apps || []).find(x => x.slug === slug);
  const list = (((app || {}).meta || {}).entities || {})[direction];
  return Array.isArray(list) ? list : [];
}

function icSyncOptions(list) {
  return list.map(e => '<option value="' + escapeHtmlAttr(e) + '">' + escapeHtml(e) + '</option>').join('');
}

function icSyncOpen(slug) {
  const pullList = icSyncEntities(slug, 'pull');
  const pushList = icSyncEntities(slug, 'push');
  showModal('Sync ' + slug,
    ((IC.status[slug] || {}).connected ? '' :
      '<p style="color:var(--warning,#f0ad4e);margin-bottom:10px"><strong>This connector has no credentials stored</strong> — ' +
      'the API will refuse a pull or push for it, and the refusal is shown here verbatim rather than hidden.</p>') +
    '<p style="color:var(--text-secondary);margin-bottom:14px">Pull asks ' + escapeHtml(slug) +
      ' for its records; push sends the payload below to it. Both are logged to this account\'s sync history either way.</p>' +
    '<div class="form-group"><label>Entity to pull</label><select id="icSyncEntityPull"' + (pullList.length ? '' : ' disabled') + '>' +
      (pullList.length ? icSyncOptions(pullList) : '<option value="">' + escapeHtml(slug) + ' declares no pullable entity</option>') + '</select></div>' +
    '<div class="form-group"><label>Entity to push</label><select id="icSyncEntityPush"' + (pushList.length ? '' : ' disabled') + '>' +
      (pushList.length ? icSyncOptions(pushList) : '<option value="">' + escapeHtml(slug) + ' declares no pushable entity</option>') + '</select></div>' +
    '<div class="form-group"><label>Push payload (JSON)</label>' +
    '<input type="text" id="icSyncData" value="[]" autocomplete="off"' + (pushList.length ? '' : ' disabled') + '>' +
    '<span class="form-hint">Only used by Push — it is sent verbatim to the partner app.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-secondary" id="icPullBtn"' + (pullList.length ? '' : ' disabled') + '>Pull from ' + escapeHtml(slug) + '</button>' +
    '<button class="btn btn-primary" id="icPushBtn"' + (pushList.length ? '' : ' disabled') + '>Push to ' + escapeHtml(slug) + '</button>');
  const pb = document.getElementById('icPullBtn');
  const ub = document.getElementById('icPushBtn');
  if (pb) pb.addEventListener('click', () => icSyncRun(slug, 'pull', pb));
  if (ub) ub.addEventListener('click', () => icSyncRun(slug, 'push', ub));
}

async function icSyncRun(slug, direction, btn) {
  const sel = document.getElementById('icSyncEntity' + (direction === 'pull' ? 'Pull' : 'Push'));
  if (!sel || !sel.value) { toast('This connector declares no ' + direction + ' entity', 'error'); return; }
  const entity = sel.value;
  let payload = { entity_type: entity };
  if (direction === 'push') {
    const raw = document.getElementById('icSyncData').value.trim() || '[]';
    try { payload.data = JSON.parse(raw); }
    catch (e) { toast('Push payload is not valid JSON: ' + e.message, 'error'); return; }
  }
  if (btn) btn.disabled = true;
  try {
    // Pull and push are spelled as two path-shaped literals (not one runtime-built suffix) so the
    // ui-coverage watch reads both sync doors as console call sites.
    const syncUrl = direction === 'pull'
      ? `/native/apps/${encodeURIComponent(slug)}/sync/pull`
      : `/native/apps/${encodeURIComponent(slug)}/sync/push`;
    const r = await API.post(syncUrl, payload);
    closeModal();
    toast(direction + ' ok — ' + ((r && r.records) || 0) + ' record(s)', 'success');
    const wrap = document.getElementById('icSyncWrap');
    if (wrap) wrap.innerHTML = card('🔄 Last ' + direction + ' (' + escapeHtml(slug) + ')',
      '<p style="color:var(--text-secondary);margin:0">' + escapeHtml(entity) + ' · status ' + escapeHtml((r && r.status) || '?') +
      ' · records ' + escapeHtml(String((r && r.records) || 0)) + '</p>');
  } catch (e) {
    toast(direction + ' failed: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function icSyncHistory(slug) {
  const wrap = document.getElementById('icSyncWrap');
  if (!wrap) return;
  wrap.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading sync history...</div>';
  try {
    const d = await API.get('/native/apps/' + encodeURIComponent(slug) + '/sync/history');
    const rows = ((d && d.sync_history) || []).map(h => [
      escapeHtml(h.direction || ''),
      escapeHtml(h.entity_type || ''),
      h.status === 'completed' ? '<span class="badge badge-success">completed</span>'
        : (h.status === 'failed' ? '<span class="badge badge-error">failed</span>' : '<span class="badge badge-muted">' + escapeHtml(h.status || '') + '</span>'),
      escapeHtml(String(h.records_succeeded == null ? 0 : h.records_succeeded)) + ' / ' + escapeHtml(String(h.records_processed == null ? 0 : h.records_processed)),
      escapeHtml(h.started_at ? new Date(h.started_at).toLocaleString() : ''),
      h.error_log ? '<code style="font-size:.7rem">' + escapeHtml(JSON.stringify(h.error_log).slice(0, 160)) + '</code>' : ''
    ]);
    wrap.innerHTML = card('🕓 Sync history — ' + escapeHtml(slug),
      '<p style="color:var(--text-secondary);margin:0">Every pull and push on this account, with what it moved and what it failed on.</p>') +
      dataTable(['Direction', 'Entity', 'Status', 'OK / seen', 'Started', 'Error'], rows,
        'No sync has run for this connector yet.');
  } catch (e) {
    wrap.innerHTML = icErr('Could not read the sync history for ' + slug, e.message);
  }
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['integrations'] = () => {
    return pageHeader('Integration Center', 'Your lead-capture apps and provider keys — every credential here is stored against THIS account (BYOK), never as a platform-wide default') +
    card('🧭 How data flows',
      '<p style="color:var(--text-secondary);margin:0">CoreSwift is the hub: the capture apps on this page <strong>push their leads INTO this account</strong> ' +
      '(capture app &rarr; CoreSwift), and CoreSwift is the single home for them. Connecting an app stores the key that lets that app deliver here. ' +
      'Provider keys below are the BYOK keys your own features call (email, SMS, LLM). ' +
      'The 💳 <strong>Payment processor</strong> card chooses who takes card payments — Stripe, NMI or Electronic Payments — ' +
      'and exactly one of them is used for checkout at a time.</p>') +
    '<div id="icLeadSourcesWrap" data-ops="ic-lead-sources"><div class="loading-wrap"><div class="spinner"></div> Loading lead sources...</div></div>' +
    '<br>' +
    '<div id="icKeysWrap" data-ops="ic-personal-keys"><div class="loading-wrap"><div class="spinner"></div> Loading API keys...</div></div>' +
    '<br>' +
    '<div id="icIncentiveWrap" data-ops="ic-incentiveswift"><div class="loading-wrap"><div class="spinner"></div> Loading IncentiveSwift...</div></div>' +
    '<div id="icNativeWrap" data-ops="ic-native"><div class="loading-wrap"><div class="spinner"></div> Loading native connectors...</div></div>' +
    '<div id="icSyncWrap" data-ops="ic-sync"></div>' +
    '<br>' +
    '<div id="icProviderWrap" data-ops="ic-providers"><div class="loading-wrap"><div class="spinner"></div> Loading provider keys...</div></div>' +
    '<br>' +
    '<div id="icMappingsWrap" data-ops="ic-tag-mappings"><div class="loading-wrap"><div class="spinner"></div> Loading tag mappings...</div></div>' +
    '<br>' +
    '<div id="icUpgradeWrap" data-ops="ic-upgrades"></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['webhooks'] = () => {
    return pageHeader('Webhooks', 'Outbound endpoints this account posts its events to',
      '<button class="btn btn-primary btn-sm" data-ops="wh-new" onclick="whOpenForm()">+ Add Endpoint</button>') +
    '<div id="whTable"><div class="loading-wrap"><div class="spinner"></div> Loading webhooks...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['native-apps'] = () => {
    return pageHeader('Native App Connectors', 'Global config for the native connector layer (AdaSwift, FunnelSwift, ZaarHub, WorkflowSwift)',
      '<button class="btn btn-primary btn-sm" data-ops="native-app-config-set" onclick="showNativeConfigModal()">+ Set App Config</button>') +
    '<div id="nativeConfigsTable" data-ops="native-app-configs"><div class="loading-wrap"><div class="spinner"></div> Loading app configs...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['webhooks'] = async () => { await loadWebhooksTab(); };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['integrations'] = async () => {
    await loadIntegrationCenter();
    await loadTagMappings();
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['native-apps'] = async () => {
    const el = document.getElementById('nativeConfigsTable');
    if (!el) return;
    try {
      const data = await API.get('/native/apps/admin/configs');
      const configs = (data && data.admin_configs) || [];
      const rows = configs.map(c => {
        const cfg = JSON.stringify(c.config || {});
        const short = cfg.length > 90 ? cfg.slice(0, 90) + '…' : cfg;
        return [
          `<span class="badge badge-primary">${escapeHtml(c.app_slug || '—')}</span>`,
          `<code style="font-size:.75rem">${escapeHtml(short)}</code>`,
          escapeHtml(c.updated_at ? new Date(c.updated_at).toLocaleString() : '—'),
          `<button class="btn btn-ghost btn-xs" data-ops="native-app-config-edit" onclick='showNativeConfigModal(${JSON.stringify(c.app_slug || '')}, ${JSON.stringify(c.config || {})})'>Edit</button>`
        ];
      });
      el.innerHTML = dataTable(['App','Config','Updated',''], rows,
        'No native app configs stored yet — use “+ Set App Config” to add one (e.g. adaswift base URL).');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('the native app settings'))}</p></div></div>`;
    }
  };

// ── IncentiveSwift automations: the connect screen + the dropdown's campaign source (kanban t_e85434ec)
// The settings live here; the key stays on the server. Only THIS account's connected IncentiveSwift
// account's active campaigns appear in the automation builder's "Add IncentiveSwift campaign" menu.
let IC_INC = null;

async function icLoadIncentiveSwift() {
  const wrap = document.getElementById('icIncentiveWrap');
  if (!wrap) return;
  wrap.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading IncentiveSwift...</div>';
  try {
    const st = await API.get('/incentiveswift/status');
    let tags = [];
    try { tags = famList(await API.get('/tags'), 'tags'); } catch (e) { tags = []; }
    IC_INC = { status: st, tags: tags };
    icRenderIncentiveSwift();
  } catch (e) {
    wrap.innerHTML = icErr('Could not read the IncentiveSwift connection', e.message);
  }
}

function icIncentiveUpdated(st) {
  if (!st || !st.cached_at) return 'never';
  const when = new Date(st.cached_at);
  const behind = Date.now() - when.getTime();
  if (!st.stale && behind >= 0 && behind < 90000) return 'just now';
  return when.toLocaleString();
}

function icRenderIncentiveSwift() {
  const wrap = document.getElementById('icIncentiveWrap');
  if (!wrap || !IC_INC) return;
  const st = IC_INC.status || {};
  const tags = IC_INC.tags || [];
  const tag = st.default_click_tag || {};
  const n = st.active_count || 0;
  const countLine = n + ' active campaign' + (n === 1 ? '' : 's') + ', updated ' + icIncentiveUpdated(st) +
    (st.stale ? ' — IncentiveSwift is not answering right now, so this is the list saved ' + icIncentiveUpdated(st) : '');
  const tagOpts = tags.slice(0, 500).map(function (t) {
    return '<option value="' + escapeHtml(t.id) + '"' + (tag.id === t.id ? ' selected' : '') + '>' + escapeHtml(t.name) + '</option>';
  }).join('');
  if (!st.connected) {
    wrap.innerHTML = card('🎁 IncentiveSwift',
      '<div style="display:flex;align-items:center;gap:8px;margin-bottom:8px"><strong>IncentiveSwift</strong>' +
        '<span class="badge badge-muted" data-ops="ic-incentive-badge">Not connected</span></div>' +
      '<p class="config-desc" style="margin:0 0 10px">Connect your IncentiveSwift account to pick its active campaigns inside a CoreSwift automation — the campaign name is linked in the email and its clicks tag the contact, with no URL copied between apps.</p>' +
      '<button class="btn btn-primary btn-sm" data-ops="ic-incentive-connect" onclick="icOpenConnect(\'incentiveswift\')">Connect IncentiveSwift</button>');
    return;
  }
  const acct = st.account || null;
  const acctOpts = acct
    ? '<option value="' + escapeHtml(acct.id) + '" selected>' + escapeHtml(acct.name) + '</option>'
    : '<option value="" selected>Connected account</option>';
  wrap.innerHTML = card('🎁 IncentiveSwift',
    '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap;margin-bottom:10px">' +
      '<div style="display:flex;align-items:center;gap:8px"><strong>IncentiveSwift</strong>' +
        '<span class="badge badge-success" data-ops="ic-incentive-badge">Connected</span></div>' +
      '<div style="display:flex;gap:6px">' +
        '<button class="btn btn-secondary btn-sm" data-ops="ic-incentive-refresh" onclick="icIncentiveRefresh(this)">Refresh</button>' +
        '<button class="btn btn-ghost btn-sm" data-ops="ic-incentive-disconnect" onclick="icIncentiveDisconnect()">Disconnect</button>' +
      '</div>' +
    '</div>' +
    '<div class="form-group"><label for="icIncentiveAccount">IncentiveSwift account</label>' +
      '<select id="icIncentiveAccount" data-ops="ic-incentive-account">' + acctOpts + '</select>' +
      '<div class="form-hint">Only this account\'s campaigns appear in your automations.</div></div>' +
    '<div class="form-group"><label for="icIncentiveTag">Tag to add when someone clicks a campaign</label>' +
      '<select id="icIncentiveTag" data-ops="ic-incentive-tag" onchange="icIncentiveSaveTag()">' + tagOpts + '</select>' +
      '<div class="form-hint">You can change this on any single link.</div></div>' +
    '<div class="form-hint" data-ops="ic-incentive-status" style="margin:0">' + escapeHtml(countLine) + '</div>');
}

async function icIncentiveRefresh(btn) {
  if (btn) btn.disabled = true;
  try {
    const st = await API.post('/incentiveswift/refresh', {});
    if (IC_INC) IC_INC.status = st;
    icRenderIncentiveSwift();
    toast((st.active_count || 0) + ' active campaign(s) — list refreshed', 'success');
  } catch (e) {
    toast('Could not refresh: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function icIncentiveSaveTag() {
  const sel = document.getElementById('icIncentiveTag');
  if (!sel) return;
  try {
    const d = await API.put('/incentiveswift/settings', { default_click_tag_id: sel.value || 'none' });
    if (IC_INC) IC_INC.status.default_click_tag = d.default_click_tag;
    toast('Default click tag saved — new campaign links use it', 'success');
  } catch (e) {
    toast('Could not save the tag: ' + e.message, 'error');
  }
}

function icIncentiveDisconnect() {
  confirmThen('Disconnect IncentiveSwift? Stored key is deleted and its campaigns stop appearing in your automations.',
    async function () {
      try {
        await API.del('/incentiveswift/connection');
        toast('IncentiveSwift disconnected', 'success');
        await icLoadApps();
        icLoadIncentiveSwift();
      } catch (e) {
        toast('Could not disconnect: ' + e.message, 'error');
      }
    });
}
