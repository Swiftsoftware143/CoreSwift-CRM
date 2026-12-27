/* CoreSwift ADMIN console module: integrations
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ========== MODAL GENERATORS ==========
// ── INTEGRATION CENTER (David fleet rule, 2026-12-15) ────────────────────────────────────────
// A catalogue GRID over the DB-backed provider catalogue (available_providers), modelled on
// Global Control:
//   * header + subtitle (pageHeader below) and a LIVE "N connected" count
//   * a category filter derived from the catalogue rows themselves
//   * one card per integration THIS APP ACTUALLY USES (coming_soon = false; a coming-soon row is
//     never rendered and there is no Connect button that does nothing)
//   * each card: name, category, one-line description, "Sign up at LINK" where the catalogue has
//     a signup_url, and Connect
//   * Connect opens the config form IN PLACE on the card: provider name, category, one-line
//     description, labelled fields, Save / Cancel, and Test where the provider supports it.
// Every value is server data: GET /available-providers (category, signup_url, requirements),
// GET /provider-keys (stored BYOK keys, masked), GET /native/apps (+ /status per capture app),
// GET /payment-processors (test state of the money arm). Nothing here is a hardcoded provider list.

const IC = { apps: [], status: {}, providers: [], keys: {}, proc: { items: [], active: null },
             overview: null, isAdmin: false, loaded: false, cat: 'All', editing: null };

const IC_ADMIN_ROLES = ['owner', 'account_owner', 'admin', 'agency_admin'];

// Pre-filled API base per capture app. The connector health-checks <base>/api/health
// (WorkflowSwift: <base>/health, FunnelSwift: <base>/v1/health), so a wrong value is caught by
// the test before anything is stored.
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

const IC_PROVIDER_ICON = { brain:'🤖', mail:'✉️', newspaper:'📰', database:'🗄️', key:'🔑', phone:'📱', message:'💬', chart:'📈', search:'🔎', globe:'🌐', '💳':'💳', briefcase:'💼', filter:'🔀', gift:'🎁', workflow:'⚙️', list:'📋', shield:'🛡️', 'dollar-sign':'💵', video:'🎬', calendar:'📅' };

function icIsAdmin() {
  return !!(STATE.user && IC_ADMIN_ROLES.indexOf(STATE.user.role) >= 0);
}

function icIcon(p) { return IC_PROVIDER_ICON[p.icon] || '🔌'; }

function icNativeApp(key) {
  return (IC.apps || []).find(function (a) { return a && a.slug === key; }) || null;
}

// The integrations this app ACTUALLY uses: the catalogue's own coming_soon=false rows.
function icCatalog() {
  return (IC.providers || []).filter(function (p) { return p && p.coming_soon !== true; });
}

function icIsConnected(p) {
  const app = icNativeApp(p.key);
  if (app) return !!(IC.status[p.key] && IC.status[p.key].connected);
  const k = IC.keys[p.key];
  return !!(k && k.is_active);
}

function icConnectedCount() {
  return icCatalog().filter(icIsConnected).length;
}

function icCategories() {
  const order = ['Lead Capture', 'Loyalty & Rewards', 'Payments', 'Email', 'SMS & Voice', 'AI', 'Calendar'];
  const seen = [];
  icCatalog().forEach(function (p) {
    const c = p.category || 'Other';
    if (seen.indexOf(c) < 0) seen.push(c);
  });
  seen.sort(function (a, b) {
    const ia = order.indexOf(a), ib = order.indexOf(b);
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  });
  return seen;
}

function icSignupHost(url) {
  try { return new URL(url).hostname.replace(/^www\./, ''); } catch (e) { return String(url || ''); }
}

function icCanTest(p) {
  if (icNativeApp(p.key)) return true;                       // live test, stores nothing
  if (IC_TESTABLE.indexOf(p.key) >= 0) return !!(IC.keys[p.key] && IC.keys[p.key].is_active);
  return false;
}

async function loadIntegrationCenter() {
  IC.isAdmin = icIsAdmin();
  await Promise.all([icLoadCatalog(), icLoadOverview()]);
  IC.loaded = true;
}

// Catalogue + this account's connection state, both from the server.
async function icLoadCatalog() {
  const el = document.getElementById('icCatalogWrap');
  if (!el) return;
  let providers = [], keys = {}, proc = { items: [], active: null };
  try {
    const res = await Promise.all([
      API.get('/available-providers'),
      API.get('/provider-keys'),
      API.get('/payment-processors').catch(function () { return null; })
    ]);
    providers = (res[0] && res[0].items) || [];
    ((res[1] && res[1].items) || []).forEach(function (k) { keys[k.provider] = k; });
    if (res[2] && Array.isArray(res[2].items)) proc = res[2];
  } catch (e) {
    el.innerHTML = icErr('Could not load the integration catalogue', e.message);
    return;
  }
  IC.providers = providers;
  IC.keys = keys;
  IC.proc = proc;
  // Capture-app connection state: one status read per registered native connector, in parallel.
  try {
    const d = await API.get('/native/apps');
    IC.apps = (d && d.apps) || [];
    const status = {};
    await Promise.all(IC.apps.map(async function (a) {
      try { status[a.slug] = await API.get('/native/apps/' + encodeURIComponent(a.slug) + '/status'); }
      catch (e) { status[a.slug] = { connected: false, status_error: e.message }; }
    }));
    IC.status = status;
  } catch (e) { IC.apps = []; IC.status = {}; }
  icRenderCatalog();
}

function icSetCat(c) { IC.cat = c; icRenderCatalog(); }

function icOpenInline(pkey) {
  IC.editing = pkey;
  icRenderCatalog();
  try {
    const inp = document.querySelector('#ic-card-' + pkey + ' input[data-ic-field]');
    if (inp) inp.focus();
  } catch (e) {}
}

function icCancelInline() { IC.editing = null; icRenderCatalog(); }

function icRenderCatalog() {
  const el = document.getElementById('icCatalogWrap');
  if (!el) return;
  const all = icCatalog();
  const cats = icCategories();
  if (IC.cat !== 'All' && cats.indexOf(IC.cat) < 0) IC.cat = 'All';
  const list = IC.cat === 'All' ? all : all.filter(function (p) { return (p.category || 'Other') === IC.cat; });

  let h = '<div class="ic-bar">' +
    '<div class="ic-count"><strong id="icConnectedCount">' + icConnectedCount() + ' connected</strong>' +
      '<span> of ' + all.length + ' integrations</span></div>' +
    '<div class="ic-chips" role="tablist" aria-label="Filter integrations by category">';
  ['All'].concat(cats).forEach(function (c) {
    const on = IC.cat === c;
    h += '<button type="button" class="ic-chip' + (on ? ' active' : '') + '" role="tab" aria-selected="' + on +
      '" onclick="icSetCat(\'' + escapeHtmlAttr(c).replace(/'/g, '&#39;') + '\')">' + escapeHtml(c) + '</button>';
  });
  h += '</div></div>';
  if (!all.length) {
    el.innerHTML = h + '<div class="card"><div class="card-body"><p style="margin:0;color:var(--text-secondary)">No integrations are registered yet.</p></div></div>';
    return;
  }
  h += '<div class="provider-grid">';
  list.forEach(function (p) { h += (IC.editing === p.key) ? icCardForm(p) : icCard(p); });
  h += '</div>';
  el.innerHTML = h;
}

// One provider card: name, category, description, sign-up link where known, Connect.
function icCard(p) {
  const on = icIsConnected(p);
  const k = IC.keys[p.key];
  const st = IC.status[p.key] || {};
  const cat = p.category || 'Other';
  let h = '<div class="provider-card' + (on ? ' connected' : '') + '" id="ic-card-' + escapeHtmlAttr(p.key) + '" data-provider="' + escapeHtmlAttr(p.key) + '">' +
    '<div class="provider-header">' +
      '<span class="provider-name">' + icIcon(p) + ' ' + escapeHtml(p.name) + '</span>' +
      '<span class="provider-status"><span class="status-dot ' + (on ? 'connected' : 'disconnected') + '"></span> ' +
        (on ? 'Connected' : 'Not connected') + '</span>' +
    '</div>' +
    '<div class="provider-cat">' + escapeHtml(cat) + '</div>' +
    '<div class="provider-desc">' + escapeHtml(p.description || '') + '</div>';
  if (p.signup_url) {
    h += '<div class="provider-signup">Sign up at <a href="' + escapeHtmlAttr(p.signup_url) +
      '" target="_blank" rel="noopener">' + escapeHtml(icSignupHost(p.signup_url)) + ' ↗</a></div>';
  }
  if (on) {
    h += '<div class="provider-meta">' +
      (k && k.api_key_masked ? '<code>' + escapeHtml(k.api_key_masked) + '</code>' : '') +
      (st.last_test_at ? ' <span>tested ' + escapeHtml(String(st.last_test_at).slice(0, 10)) + '</span>' : '') +
      '</div>';
  }
  if (on && IC_PROCESSORS.indexOf(p.key) >= 0) {
    const row = icProcRow(p.key);
    const passed = !!(row && row.test_passed === true);
    const active = !!(IC.proc && IC.proc.active === p.key) || !!(row && row.active);
    h += '<div class="provider-meta">' + (active
      ? '<span style="color:#059669;font-weight:600">Active for checkout</span>'
      : (passed ? '<span style="color:#059669;font-weight:600">\u2713 Test connection passed</span>'
                : '<span style="color:#b45309;font-weight:600">Not proved yet — open Manage and press Test</span>')) + '</div>';
    if (!active) {
      h += '<button type="button" class="btn btn-ghost btn-xs btn-block" style="margin-bottom:6px" onclick="icMakeProviderActive(\'' +
        escapeHtmlAttr(p.key) + '\', this)"' + (passed ? '' : ' disabled title="Pass the test connection first"') +
        '>Make active for checkout</button>';
    }
  }
  h += '<div class="provider-actions">' +
    '<button type="button" class="btn ' + (on ? 'btn-secondary' : 'btn-primary') + ' btn-sm btn-block" onclick="icOpenInline(\'' +
      escapeHtmlAttr(p.key) + '\')">' + (on ? 'Manage' : 'Connect') + '</button>';
  if (on) {
    h += '<button type="button" class="btn btn-ghost btn-xs btn-block" style="margin-top:6px" onclick="icDisconnectInline(\'' +
      escapeHtmlAttr(p.key) + '\')">Disconnect</button>';
  }
  return h + '</div></div>';
}

// The fields the config form shows for this provider — from the catalogue row (a native capture
// app mirrors its connector's auth_fields). Each one is a LABELLED input (label for=id).
function icFormFields(p) {
  const out = [];
  const app = icNativeApp(p.key);
  if (app) {
    const fields = (app.auth_fields && app.auth_fields.length) ? app.auth_fields : ['api_key'];
    fields.forEach(function (f) {
      out.push({ id: f, kind: '', key: f,
        label: IC_FIELD_LABEL[f] || f.replace(/_/g, ' '),
        type: /key|secret|token|password/i.test(f) ? 'password' : 'text',
        hint: IC_FIELD_HINT[f] || '',
        value: f === 'base_url' ? (IC_BASE_DEFAULT[p.key] || '') : '',
        placeholder: /key|secret|token|password/i.test(f) ? ('paste your ' + p.name + ' key') : '' });
    });
    return out;
  }
  const existing = IC.keys[p.key] || {};
  out.push({ id: 'api_key', kind: '', key: 'api_key', label: 'API Key', type: 'password', hint: '',
    value: '', placeholder: 'paste your ' + p.name + ' key' });
  if (p.requires_base_url) {
    out.push({ id: 'base_url', kind: '', key: 'base_url', label: 'Base URL', type: 'text',
      hint: IC_FIELD_HINT.base_url, value: existing.base_url || '', placeholder: '' });
  }
  (p.requires_metadata || []).forEach(function (f) {
    out.push({ id: 'meta_' + f, kind: 'meta', key: f, label: IC_FIELD_LABEL[f] || f.replace(/_/g, ' '),
      type: 'text', hint: IC_FIELD_HINT[f] || ('Required by ' + p.name + ' alongside the key.'),
      value: (existing.metadata && existing.metadata[f]) || '', placeholder: '' });
  });
  (p.requires_secrets || []).forEach(function (f) {
    const masked = (existing.secrets_masked && existing.secrets_masked[f]) || '';
    out.push({ id: 'secret_' + f, kind: 'secret', key: f, label: IC_FIELD_LABEL[f] || f.replace(/_/g, ' '),
      type: 'password', hint: IC_FIELD_HINT[f] || ('Stored sealed with your other ' + p.name + ' credentials; never shown back in full.'),
      value: '', placeholder: masked ? ('saved: ' + masked + ' — leave blank to keep') : ('paste ' + f.replace(/_/g, ' ')) });
  });
  return out;
}

// The config form, IN PLACE on the card: provider name, category, one-line description,
// labelled fields, Save / Cancel, Test where supported.
function icCardForm(p) {
  const cat = p.category || 'Other';
  const fields = icFormFields(p);
  const canTest = icCanTest(p);
  let h = '<div class="provider-card ic-editing" id="ic-card-' + escapeHtmlAttr(p.key) + '" data-provider="' + escapeHtmlAttr(p.key) + '">' +
    '<div class="ic-form-title"><strong>' + icIcon(p) + ' ' + escapeHtml(p.name) + '</strong>' +
      '<span class="provider-cat">' + escapeHtml(cat) + '</span></div>' +
    '<p class="ic-form-desc">' + escapeHtml(p.description || '') + '</p>';
  fields.forEach(function (f) {
    const id = 'icF_' + p.key + '_' + f.id;
    h += '<div class="form-group">' +
      '<label for="' + escapeHtmlAttr(id) + '">' + escapeHtml(f.label) + '</label>' +
      '<input type="' + f.type + '" id="' + escapeHtmlAttr(id) + '" data-ic-field="' + escapeHtmlAttr(f.id) + '"' +
        (f.kind ? ' data-ic-kind="' + escapeHtmlAttr(f.kind) + '"' : '') +
        ' data-ic-key="' + escapeHtmlAttr(f.key) + '"' +
        ' value="' + escapeHtmlAttr(f.value || '') + '"' +
        (f.placeholder ? ' placeholder="' + escapeHtmlAttr(f.placeholder) + '"' : '') + ' autocomplete="off">' +
      (f.hint ? '<span class="form-hint">' + escapeHtml(f.hint) + '</span>' : '') +
      '</div>';
  });
  h += '<p class="form-hint" style="display:block;margin:0 0 10px">Stored on this account only. ' +
    'The full key is never shown again after saving.</p>' +
    '<div class="ic-form-actions">' +
      '<button type="button" class="btn btn-primary btn-sm" onclick="icSaveInline(\'' + escapeHtmlAttr(p.key) + '\', this)">Save</button>' +
      '<button type="button" class="btn btn-ghost btn-sm" onclick="icCancelInline()">Cancel</button>' +
      (canTest ? '<button type="button" class="btn btn-secondary btn-sm" onclick="icTestInline(\'' + escapeHtmlAttr(p.key) + '\', this)">Test</button>' : '') +
    '</div></div>';
  return h;
}

function icReadInlineForm(pkey) {
  const card = document.getElementById('ic-card-' + pkey);
  const out = { values: {}, meta: {}, secrets: {} };
  if (!card) return out;
  card.querySelectorAll('input[data-ic-field]').forEach(function (inp) {
    const name = inp.getAttribute('data-ic-field');
    const kind = inp.getAttribute('data-ic-kind') || '';
    const key = inp.getAttribute('data-ic-key') || name;
    const v = String(inp.value || '').trim();
    out.values[name] = v;
    if (kind === 'meta' && v) out.meta[key] = v;
    if (kind === 'secret' && v) out.secrets[key] = v;
  });
  return out;
}

async function icSaveInline(pkey, btn) {
  const p = IC.providers.find(function (x) { return x.key === pkey; });
  if (!p) return;
  const app = icNativeApp(pkey);
  const form = icReadInlineForm(pkey);
  if (!form.values.api_key) { toast('Enter the API key for ' + p.name, 'error'); return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Saving…'; }
  try {
    if (app) {
      const creds = {};
      Object.keys(form.values).forEach(function (k) { if (form.values[k]) creds[k] = form.values[k]; });
      const r = await API.post('/native/apps/' + encodeURIComponent(app.slug) + '/connect', { credentials: creds });
      toast((r && r.message) || (p.name + ' connected'), 'success');
    } else {
      const payload = { provider: pkey, api_key: form.values.api_key, is_active: true };
      if (form.values.base_url) payload.base_url = form.values.base_url;
      if (Object.keys(form.meta).length) payload.metadata = form.meta;
      if (Object.keys(form.secrets).length) payload.secrets = form.secrets;
      const requiredMeta = (p.requires_metadata || []);
      const missing = requiredMeta.filter(function (f) { return !form.meta[f]; });
      await API.post('/provider-keys', payload);
      toast(missing.length
        ? 'Key saved, but ' + missing.join(', ') + ' is still empty — the provider will refuse until it is filled'
        : 'Key saved for this account', missing.length ? 'info' : 'success');
    }
    IC.editing = null;
    await icLoadCatalog();
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Save'; }
  }
}

// Test — supported for the capture apps (live test of the typed credentials, stores nothing) and
// for the payment processors (proves the SAVED keys without moving money).
async function icTestInline(pkey, btn) {
  const p = IC.providers.find(function (x) { return x.key === pkey; });
  if (!p) return;
  const app = icNativeApp(pkey);
  if (btn) { btn.disabled = true; btn.textContent = 'Testing…'; }
  try {
    if (app) {
      const form = icReadInlineForm(pkey);
      const creds = {};
      Object.keys(form.values).forEach(function (k) { if (form.values[k]) creds[k] = form.values[k]; });
      const r = await API.post('/native/apps/' + encodeURIComponent(app.slug) + '/test', { credentials: creds });
      if (r && r.success) toast((r.app_name || p.name) + ': ' + r.message, 'success');
      else toast('Test failed: ' + ((r && r.message) || 'no response'), 'error');
    } else {
      const r = await API.post('/payment-processors/' + encodeURIComponent(pkey) + '/test');
      toast((r && r.ok ? 'Test passed — ' : 'Test failed — ') + ((r && r.message) || 'no answer from the provider'),
        r && r.ok ? 'success' : 'error');
      await icLoadCatalog();
    }
  } catch (e) {
    toast('Test failed: ' + e.message, 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Test'; }
  }
}

async function icDisconnectInline(pkey) {
  const p = IC.providers.find(function (x) { return x.key === pkey; }) || { key: pkey, name: pkey };
  const app = icNativeApp(pkey);
  if (!confirm(app
    ? ('Disconnect ' + p.name + '? Its stored credentials are deleted and its leads stop flowing in.')
    : ('Remove the ' + p.name + ' key from this account?'))) return;
  try {
    if (app) await API.post('/native/apps/' + encodeURIComponent(app.slug) + '/disconnect', {});
    else await API.del('/provider-keys/' + encodeURIComponent(pkey));
    toast(p.name + ' disconnected', 'success');
  } catch (e) {
    toast('Could not disconnect: ' + e.message, 'error');
  }
  IC.editing = null;
  await icLoadCatalog();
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
async function icTestProvider(key, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Testing…'; }
  try {
    const r = await API.post('/payment-processors/' + encodeURIComponent(key) + '/test');
    toast((r.ok ? 'Test passed — ' : 'Test failed — ') + ((r && r.message) || 'no answer from the provider'),
      r.ok ? 'success' : 'error');
  } catch (e) {
    toast('Test could not run: ' + e.message, 'error');
  }
  await icLoadCatalog();
}
async function icMakeProviderActive(key, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Saving…'; }
  try {
    await API.put('/payment-processors', { provider: key });
    toast('Checkout now charges on ' + key + '.', 'success');
  } catch (e) {
    toast('Could not set the processor: ' + e.message, 'error');
  }
  await icLoadCatalog();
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

TAB_RENDERERS['integrations'] = () => {
    return pageHeader('Integration Center',
      'The services this workspace actually uses — connect each one with your own account credentials (BYOK) and see what is feeding your CRM') +
    '<div id="icCatalogWrap" data-ops="ic-catalog"><div class="loading-wrap"><div class="spinner"></div> Loading integrations...</div></div>' +
    '<div id="icLeadSourcesWrap" data-ops="ic-lead-sources"><div class="loading-wrap"><div class="spinner"></div> Loading lead sources...</div></div>' +
    '<div id="icKeysWrap" data-ops="ic-personal-keys"><div class="loading-wrap"><div class="spinner"></div> Loading API keys...</div></div>';
  };

TAB_LOADERS['integrations'] = async () => {
    await loadIntegrationCenter();
  };
