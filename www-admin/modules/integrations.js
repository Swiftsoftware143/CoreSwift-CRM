/* CoreSwift ADMIN console module: integrations
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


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

const IC = { apps: [], status: {}, providers: [], keys: {}, overview: null, isAdmin: false, loaded: false };

const IC_ADMIN_ROLES = ['owner', 'account_owner', 'admin', 'agency_admin'];

// The sister products, as cross-sell/upgrade paths. A tenant who already runs one of
// these and not CoreSwift is exactly who the upsell targets.
const IC_SISTERS = [
  { slug:'funnelswift',          name:'FunnelSwift',          url:'https://app.funnelswift.net',         pitch:'Sales funnels and landing pages. Funnel opt-ins land in CoreSwift as contacts.' },
  { slug:'workflowswift',        name:'WorkflowSwift',        url:'https://app.workflowswift.com',       pitch:'Workflow automation on n8n — enrich and route leads before they reach the CRM.' },
  { slug:'missedcall-responder', name:'MissedCall Responder', url:'https://app.missedcallrespondr.com',   pitch:'Missed-call text-back. Every recovered caller becomes a lead in CoreSwift.' },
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

const IC_FIELD_LABEL = {
  api_key: 'API Key',
  base_url: 'API Base URL',
  webhook_secret: 'Webhook Secret',
  publishable_key: 'Publishable Key',
  tokenization_key: 'Tokenization Key',
  webhook_signing_secret: 'Webhook Signing Secret',
  username: 'Username',
  terminal_id: 'Terminal ID'
};

const IC_FIELD_HINT = {
  base_url: 'The address this app answers on, e.g. https://app.funnelswift.net — the connection test calls it directly.',
  webhook_secret: 'The signing secret this app sends with its webhook payloads.',
  webhook_signing_secret: 'The signing secret from the payment processor\u2019s own webhook page. Without it a payment arrives but the plan can never be switched on, because the app refuses to act on a delivery it cannot verify.',
  publishable_key: 'The public key from the processor\u2019s own dashboard. It is stored sealed with the rest of the credentials.',
  tokenization_key: 'NMI\u2019s tokenization key, from your NMI account.',
  username: 'The NMI account username that owns the security key.',
  terminal_id: 'Your Merchant360 / EPI terminal identifier.'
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
      if (act === 'connect') icOpenConnect(slug);
      else if (act === 'disconnect') icDisconnectApp(slug);
      else if (act === 'provider') icOpenProvider(provider);
      else if (act === 'provider-del') icDeleteProvider(provider);
      else if (act === 'provider-test') icTestProvider(provider, b);
      else if (act === 'provider-active') icMakeProviderActive(provider, b);
    });
  });
  el.querySelectorAll('[data-ic-toggle]').forEach(c => {
    c.addEventListener('change', () => icToggleProvider(c.getAttribute('data-ic-toggle'), c.checked));
  });
}

async function loadIntegrationCenter() {
  IC.isAdmin = icIsAdmin();
  await Promise.all([icLoadApps(), icLoadProviders(), icLoadOverview()]);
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
  } catch (e) {
    toast('Could not connect: ' + e.message, 'error');
    if (btn) btn.disabled = false;
  }
}

async function icDisconnectApp(slug) {
  if (!confirm('Disconnect ' + slug + '? Its stored credentials are deleted and its leads stop flowing in.')) return;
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
  let providers = [], keys = {}, proc = { items: [], active: null };
  try {
    const res = await Promise.all([API.get('/available-providers'), API.get('/provider-keys'),
      API.get('/payment-processors').catch(() => null)]);
    providers = (res[0] && res[0].items) || [];
    ((res[1] && res[1].items) || []).forEach(k => { keys[k.provider] = k; });
    if (res[2] && Array.isArray(res[2].items)) proc = res[2];
  } catch (e) {
    wrap.innerHTML = icErr('Could not load provider keys', e.message);
    return;
  }
  IC.providers = providers;
  IC.keys = keys;
  IC.proc = proc;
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
      icProcControls(p, k) +
      '</div>';
  });
  html += '</div>';

  el.innerHTML = html;
  icBind(el);
}

// ── PAYMENT PROCESSOR CONTROLS (the money arm, 2026-12-02) ──────────────────────────────────
// The server has held `POST /api/payment-processors/:provider/test` (proves the keys without moving
// money) and `PUT /api/payment-processors` (chooses the processor checkout uses) since kanban
// t_4241f51d, and the Plans pane tells the operator to "press Test connection" — but NO console
// control called either route, so a processor could never pass its test, the plan editor only offers
// processors that PASSED, and the till could not be opened even with real keys pasted. These two
// buttons are the missing half; they read the same routes the plan editor trusts.
const IC_PROCESSORS = ['stripe', 'nmi', 'epi'];
// THE SECOND RAIL IS TESTABLE TOO. PayPal holds its credentials in the same table and its rail is
// proved the same way (a token exchange that moves no money), but it is NOT a plan's card processor:
// "Make active for checkout" means something only for the three above, so PayPal gets the Test
// connection button and no processor choice. Without this, an operator who pasted PayPal keys had no
// way to prove them from the console at all (t_85e3eab3).
const IC_TESTABLE = ['stripe', 'nmi', 'epi', 'paypal'];
function icProcRow(key) {
  const proc = (IC.proc && Array.isArray(IC.proc.items)) ? IC.proc.items : [];
  return proc.find(i => i && i.provider === key) || null;
}
function icProcControls(p, k) {
  if (!p || IC_TESTABLE.indexOf(p.key) < 0) return '';
  const row = icProcRow(p.key);
  if (!k) {
    return '<div style="margin-top:8px;font-size:.74rem;color:var(--text-muted)">Paste the keys first — ' +
      'a payment processor can only be tested and attached once its credentials are stored.</div>';
  }
  const active = !!(IC.proc && IC.proc.active === p.key) || !!(row && row.active);
  const passed = !!(row && row.test_passed === true);
  const state = passed
    ? '<div style="margin-top:8px;font-size:.76rem;color:#059669;font-weight:600">✓ Test connection passed' +
        (row && row.tested_at ? ' · ' + escapeHtml(String(row.tested_at).slice(0, 10)) : '') + '</div>'
    : '<div style="margin-top:8px;font-size:.76rem;color:#b45309;font-weight:600">Not proved yet — press Test connection</div>' +
      (row && row.test_message ? '<div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(row.test_message) + '</div>' : '');
  const isCard = IC_PROCESSORS.indexOf(p.key) >= 0;
  if (!isCard) {
    // PayPal: prove the paste, choose nothing. The rail is offered at the till as soon as its keys
    // and webhook id are saved, so there is no processor to make active.
    return '<div style="margin-top:8px;font-size:.74rem;color:var(--text-muted)">' +
        'The PayPal rail opens at the till once these keys and the webhook id are saved. ' +
        'Test connection proves them without taking any money.</div>' +
      (passed
        ? '<div style="margin-top:8px;font-size:.76rem;color:#059669;font-weight:600">✓ Test connection passed' +
            (row && row.tested_at ? ' · ' + escapeHtml(String(row.tested_at).slice(0, 10)) : '') + '</div>'
        : '<div style="margin-top:8px;font-size:.76rem;color:#b45309;font-weight:600">Not proved yet — press Test connection</div>' +
          (row && row.test_message ? '<div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(row.test_message) + '</div>' : '')) +
      '<button class="btn btn-secondary btn-xs btn-block" style="margin-top:6px" data-ic="provider-test" data-provider="' +
        escapeHtmlAttr(p.key) + '">Test connection</button>';
  }
  return state +
    '<button class="btn btn-secondary btn-xs btn-block" style="margin-top:6px" data-ic="provider-test" data-provider="' +
      escapeHtmlAttr(p.key) + '">Test connection</button>' +
    (active
      ? '<div style="margin-top:6px;font-size:.76rem;color:#059669;font-weight:600">Active for checkout</div>'
      : '<button class="btn btn-ghost btn-xs btn-block" style="margin-top:6px" data-ic="provider-active" data-provider="' +
          escapeHtmlAttr(p.key) + '"' + (passed ? '' : ' disabled title="Pass the test connection first"') +
          '>Make active for checkout</button>');
}
async function icTestProvider(key, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Testing…'; }
  try {
    const r = await API.post('/payment-processors/' + encodeURIComponent(key) + '/test');
    toast((r.ok ? 'Test passed — ' : 'Test failed — ') + ((r && r.message) || 'no answer from the provider'),
      r.ok ? 'success' : 'error');
  } catch (e) {
    toast('Test could not run: ' + e.message, 'error');
  }
  await icLoadProviders();
}
async function icMakeProviderActive(key, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Saving…'; }
  try {
    await API.put('/payment-processors', { provider: key });
    toast('Checkout now charges on ' + key + '.', 'success');
  } catch (e) {
    toast('Could not set the processor: ' + e.message, 'error');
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
  // Non-secret companion fields the catalogue requires beside the key (`requires_metadata`):
  // NMI asks for a username, EPI for a terminal id.
  (p.requires_metadata || []).forEach(f => {
    const cur = (existing && existing.metadata && existing.metadata[f]) || '';
    body += '<div class="form-group"><label>' + escapeHtml(IC_FIELD_LABEL[f] || f.replace(/_/g, ' ')) + '</label>' +
      '<input type="text" id="icPkMeta_' + escapeHtmlAttr(f) + '" value="' + escapeHtmlAttr(cur) + '" autocomplete="off">' +
      '<span class="form-hint">' + escapeHtml(IC_FIELD_HINT[f] || ('Required by ' + p.name + ' alongside the key.')) + '</span></div>';
  });
  // The companions that are CREDENTIALS (`requires_secrets`): a password input each, sealed
  // server-side and read back only as a mask. Before this the admin console collected just the
  // primary key, so a Stripe operator could never store the webhook signing secret — the receiver
  // then refused every real payment with "no workspace has a stripe webhook signing secret", which
  // meant money could be taken and the plan never switched. Leaving a field blank keeps what is stored.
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
  const requiredMeta = (prov.requires_metadata || []);
  const meta = {};
  requiredMeta.forEach(f => {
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
  const missingMeta = requiredMeta.filter(f => !meta[f]);
  try {
    await API.post('/provider-keys', payload);
    closeModal();
    toast(missingMeta.length
      ? 'Key saved, but ' + missingMeta.join(', ') + ' is still empty — the provider will refuse until it is filled'
      : 'Key saved for this account', missingMeta.length ? 'info' : 'success');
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
  if (!confirm('Remove the ' + pkey + ' key from this account?')) return;
  try {
    await API.del('/provider-keys/' + encodeURIComponent(pkey));
    toast(pkey + ' key removed', 'success');
    await icLoadProviders();
  } catch (e) {
    toast('Could not remove: ' + e.message, 'error');
  }
}

// ── Lead sources + API keys (live from /api/integration-center/overview) ──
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
  el.innerHTML = html;
}

// ONE vocabulary for a key's role, shared by the Integration Center list, the once-shown card and
// the MCP page. The API answers `workspace` | `read_only` (src/personal_api_keys.rs::ROLE_*); the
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
  return 'Read and write (workspace)';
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
    (k.is_active && k.recoverable !== false
      ? '<button class="btn btn-ghost btn-xs" onclick="icViewKey(\'' + escapeHtmlAttr(k.id) + '\')">View</button> '
      : '') +
    '<button class="btn btn-ghost btn-xs" onclick="icRotateKey(\'' + escapeHtmlAttr(k.id) + '\')">Rotate</button> ' +
    '<button class="btn btn-ghost btn-xs" onclick="icRevokeKey(\'' + escapeHtmlAttr(k.id) + '\')">Revoke</button>'
  ]);
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">Each key is this account&#39;s identity: a capture app uses one to deliver leads in, and an AI/MCP client uses one to read this account. ' +
    'A <strong>read + write</strong> key can read and change this account; a <strong>read + write, no delete</strong> key can do the same except delete — every delete is refused at the key itself; a <strong>read-only</strong> key can only read — every make-or-change call through it is refused with a sentence and writes nothing. ' +
    'The page shows only the prefix; <strong>View</strong> shows the full key in one click so you can copy it again — every view is recorded, and nothing is consumed by looking. A row marked <strong>cannot be shown</strong> predates recoverable storage: Rotate it to get a key you can display. <strong>' + active + '</strong> active of ' + items.length + ' total.</p>' +
    dataTable(['Name', 'Prefix', 'Role', 'Status', 'Last used', 'Created', ''], rows,
      'No keys yet — create one and paste it into a capture app\'s CoreSwift integration, or into an AI client.');
  const footer = '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
    '<div class="form-group" style="margin:0"><label for="icNewKeyName">Name (optional)</label>' +
      '<input id="icNewKeyName" placeholder="e.g. Claude desktop" style="width:170px"></div>' +
    '<div class="form-group" style="margin:0"><label for="icNewKeyRole">Role</label>' +
      '<select id="icNewKeyRole" style="width:270px;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)">' +
        '<option value="workspace">Read and write (workspace)</option>' +
        '<option value="read_write_no_delete">Read and write — cannot delete</option>' +
        '<option value="read_only">Read-only — cannot create or change anything</option>' +
      '</select></div>' +
    '<button class="btn btn-primary btn-sm" onclick="icCreateKey()">+ Create API key</button>' +
    '</div>';
  el.innerHTML = card('🔑 API keys (csk_…)', body, footer);
}

async function icCreateKey() {
  // The role picker lives in the Integration Center card. An operator issuing a credential for a
  // capture app or an AI client must be able to choose a read-only key right here — the tenant
  // console has offered this since t_5c021107 and this fork is the same SPA.
  const roleEl = document.getElementById('icNewKeyRole');
  const nameEl = document.getElementById('icNewKeyName');
  const role = (roleEl && roleEl.value) || 'workspace';
  if (role !== 'workspace' && role !== 'read_only' && role !== 'read_write_no_delete') { toast('Choose a key role', 'error'); return; }
  const fallback = icKeyRoleIsReadOnly(role) ? 'Read-only key' : (icKeyRoleCannotDelete(role) ? 'No-delete key' : 'Workspace key');
  const name = ((nameEl && nameEl.value) || '').trim() || fallback;
  try {
    const d = await API.post('/personal-api-keys', { name: name, role: role });
    await icShowKeyOnce(d, 'Key created');
  } catch (e) {
    toast('Could not create key: ' + e.message, 'error');
  }
}

async function icRotateKey(id) {
  // rotate_key mints with the role the row already carries (src/personal_api_keys.rs), so a
  // read-only key cannot silently come back as a read-write credential — say so in the confirm.
  if (!confirm('Rotate this key? It keeps its role, and the current secret stops working immediately.')) return;
  try {
    const d = await API.post('/personal-api-keys/' + encodeURIComponent(id) + '/rotate', {});
    await icShowKeyOnce(d, 'Key rotated');
  } catch (e) {
    toast('Could not rotate: ' + e.message, 'error');
  }
}

async function icRevokeKey(id) {
  if (!confirm('Revoke this key? Any app still using it stops delivering leads.')) return;
  try {
    await API.del('/personal-api-keys/' + encodeURIComponent(id));
    toast('Key revoked', 'success');
    await icLoadOverview();
  } catch (e) {
    toast('Could not revoke: ' + e.message, 'error');
  }
}

// kanban t_76d82f06 / plan §6.2 — View is ONE CLICK. A console session is the whole credential:
// `POST /api/personal-api-keys/:id/reveal` takes no password and no body, opens the sealed copy and
// writes a personal_api_key_reveals row (who, when, which prefix, from where). The old bespoke
// fetch existed only because a wrong password was a 401 that would have ended the session; there is
// no password arm any more, so a 401 now really means the session ended and API.post's own handling
// is correct. Copy is its own control and never echoes the secret into a toast.
async function icViewKey(id) {
  let d = null;
  try {
    d = await API.post('/personal-api-keys/' + encodeURIComponent(id) + '/reveal', {});
  } catch (e) {
    toast('Could not show key: ' + e.message, 'error');
    return;
  }
  if (!d || !d.key) { toast('Could not show key: the server returned no key', 'error'); return; }
  showModal('Your API key',
    '<p style="margin:0 0 8px">This is the same key as before — nothing was replaced, and this view is recorded.</p>' +
    '<p style="margin:0 0 8px" id="icNewKeyRoleLine">Role: <strong>' + icKeyRoleLabel(d.role) + '</strong> — ' +
      escapeHtml(icKeyRoleDetail(d.role)) + '</p>' +
    '<div class="form-group"><label>Key</label><input id="icRevealedKey" readonly value="' + escapeHtmlAttr(d.key) + '"></div>' +
    '<div style="font-size:.75rem;color:var(--text-muted)">Prefix ' + escapeHtml(d.prefix || '') + '</div>',
    '<button class="btn btn-secondary" onclick="closeModal()">Done</button>' +
    '<button class="btn btn-primary" onclick="icCopyRevealedKey()">Copy key</button>');
  const shown = document.getElementById('icRevealedKey');
  if (shown) { shown.focus(); shown.select(); }
}

// Copy the shown key WITHOUT printing it: `tlCopyUrl`'s toast quotes the payload, which is fine for
// a link and wrong for a credential.
function icCopyRevealedKey() {
  const inp = document.getElementById('icRevealedKey');
  const s = inp ? String(inp.value || '') : '';
  if (!s) { toast('Nothing to copy', 'error'); return; }
  const fallback = function () {
    inp.focus(); inp.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch (e) { ok = false; }
    return ok;
  };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(s).then(function () { toast('Key copied', 'success'); },
      function () { toast(fallback() ? 'Key copied' : 'Could not copy — select the key and copy it', fallback() ? 'success' : 'error'); });
  } else {
    toast(fallback() ? 'Key copied' : 'Could not copy — select the key and copy it', fallback() ? 'success' : 'error');
  }
}

async function icShowKeyOnce(d, title) {
  const role = d && d.role;
  showModal(escapeHtml(title),
    '<p style="margin:0 0 8px">' + (icKeyRoleIsReadOnly(role)
      ? 'Paste this into the app or AI client that should only READ this account — this is a read-only key. '
      : (icKeyRoleCannotDelete(role)
        ? 'Paste this into the app or AI client — this key can read and change this account but cannot delete: every delete is refused at the key itself. '
        : 'Paste this into the capture app or AI client — this key can read and change this account. ')) +
    'You can see it again later with <strong>View</strong> on its row — one click, and the view is recorded.</p>' +
    '<p style="margin:0 0 8px" id="icNewKeyRoleLine">Role: <strong>' + icKeyRoleLabel(role) + '</strong> — ' +
      escapeHtml(icKeyRoleDetail(role)) + '</p>' +
    '<div class="form-group"><label>Key</label><input id="icNewKey" readonly value="' + escapeHtmlAttr(d && d.key || '') + '"></div>' +
    '<div style="font-size:.75rem;color:var(--text-muted)">Prefix ' + escapeHtml(d && d.prefix || '') + '</div>',
    '<button class="btn btn-secondary" onclick="closeModal()">Done</button>');
  const inp = document.getElementById('icNewKey');
  if (inp) { inp.focus(); inp.select(); }
  await icLoadOverview();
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
    '<p style="color:var(--text-secondary);margin:0">These products feed CoreSwift. A customer who already runs one of them is the natural ' +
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
      '<a href="#" onclick="switchTab(\'features-plans\');return false">Open Modules &amp; Plans</a> to see what this account is entitled to.</p>';
  }
  el.innerHTML = html;
}
TAB_RENDERERS['integrations'] = () => {
    return pageHeader('Integration Center', 'Your lead-capture apps and provider keys — every credential here is stored against THIS account (BYOK), never as a platform-wide default') +
    card('🧭 How data flows',
      '<p style="color:var(--text-secondary);margin:0">CoreSwift is the hub: the capture apps on this page <strong>push their leads INTO this account</strong> ' +
      '(capture app &rarr; CoreSwift), and CoreSwift is the single home for them. Connecting an app stores the key that lets that app deliver here. ' +
      'Provider keys below are the BYOK keys your own features call (email, SMS, LLM).</p>') +
    '<div id="icLeadSourcesWrap" data-ops="ic-lead-sources"><div class="loading-wrap"><div class="spinner"></div> Loading lead sources...</div></div>' +
    '<br>' +
    '<div id="icKeysWrap" data-ops="ic-personal-keys"><div class="loading-wrap"><div class="spinner"></div> Loading API keys...</div></div>' +
    '<br>' +
    '<div id="icNativeWrap" data-ops="ic-native"><div class="loading-wrap"><div class="spinner"></div> Loading native connectors...</div></div>' +
    '<br>' +
    '<div id="icProviderWrap" data-ops="ic-providers"><div class="loading-wrap"><div class="spinner"></div> Loading provider keys...</div></div>' +
    '<br>' +
    '<div id="icUpgradeWrap" data-ops="ic-upgrades"></div>';
  };

TAB_LOADERS['integrations'] = async () => {
    await loadIntegrationCenter();
  };
