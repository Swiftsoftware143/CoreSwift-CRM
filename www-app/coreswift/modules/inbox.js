/* CoreSwift console module: inbox
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ========== ROUND 7 — ADMIN OPS CONTROLS ==========
// Portfolio companies + cross-app sync + integration targets · native app configs ·
// private-email limits, retention and purge. Every control calls an EXISTING route:
//   GET    /api/admin/portfolio-companies           POST /api/portfolio
//   POST   /api/admin/portfolio-sync                GET|POST /api/portfolio/:id/targets
//   GET    /api/native/apps/admin/configs           PATCH    /api/native/apps/admin/:app_slug
//   GET    /api/private-email/admin/limits          GET|PATCH /api/private-email/admin/limits/:tenant_id/retention
//   POST   /api/private-email/admin/purge/run
let PE_TENANTS = [];

function peTenantOptions(selected) {
  if (!PE_TENANTS.length) return '<option value="">(no tenants returned)</option>';
  return '<option value="">— select tenant —</option>' + PE_TENANTS.map(t =>
    '<option value="' + escapeHtmlAttr(t.id) + '"' + (t.id === selected ? ' selected' : '') + '>' +
    escapeHtml(t.name || t.slug || t.id) + '</option>').join('');
}

function useTenantRetention(tenantId) {
  const sel = document.getElementById('peRetTenant');
  if (sel) sel.value = tenantId;
  loadRetentionForTenant();
}

async function loadRetentionForTenant() {
  const sel = document.getElementById('peRetTenant');
  const st = document.getElementById('peRetStatus');
  const daysEl = document.getElementById('peRetDays');
  if (!sel || !sel.value) { toast('Select a tenant first', 'warning'); return; }
  try {
    const r = await API.get('/private-email/admin/limits/' + encodeURIComponent(sel.value) + '/retention');
    if (daysEl && r && r.retention_days) daysEl.value = r.retention_days;
    if (st) st.textContent = 'Current retention: ' + ((r && r.retention_days) || '—') + ' days · last purge: ' + ((r && r.last_purged_at) || 'never');
  } catch(e) {
    if (st) st.textContent = 'Failed to load retention: ' + e.message;
  }
}

async function saveRetentionForTenant() {
  const sel = document.getElementById('peRetTenant');
  const daysEl = document.getElementById('peRetDays');
  const st = document.getElementById('peRetStatus');
  if (!sel || !sel.value) { toast('Select a tenant first', 'warning'); return; }
  const days = parseInt(daysEl ? daysEl.value : '0', 10);
  if (!days || days < 30 || days > 3650) { toast('Retention must be between 30 and 3650 days', 'error'); return; }
  try {
    await API.call('PATCH', '/private-email/admin/limits/' + encodeURIComponent(sel.value) + '/retention', { retention_days: days });
    toast('Retention saved (' + days + ' days)', 'success');
    if (st) st.textContent = 'Saved — retention is now ' + days + ' days.';
    if (TAB_LOADERS['email-admin']) TAB_LOADERS['email-admin']();
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

function purgeConfirmWord() {
  const sel = document.getElementById('purgeScope');
  return (sel && sel.value) ? 'PURGE' : 'PURGE ALL';
}

function purgeConfirmCheck() {
  const word = purgeConfirmWord();
  const label = document.getElementById('purgeWord');
  if (label) label.textContent = word;
  const input = document.getElementById('purgeConfirm');
  if (input) input.placeholder = word;
  const typed = input ? input.value : '';
  const btn = document.getElementById('purgeRunBtn');
  if (btn) btn.disabled = typed.trim().toUpperCase() !== word;
}

function showPurgeModal(preselectTenantId) {
  showModal('🧨 Purge Expired Email Data',
    '<p style="color:var(--error);font-weight:600">Destructive and irreversible — email older than the retention window is deleted permanently.</p>' +
    '<div class="form-group"><label>Scope</label><select id="purgeScope" data-ops="pe-purge-scope" onchange="purgeConfirmCheck()">' +
      '<option value="">— all tenants (global purge) —</option>' + peTenantOptions(preselectTenantId) + '</select></div>' +
    '<p class="form-hint">Leave the scope empty to purge every tenant on the platform; pick one tenant to limit the run.</p>' +
    '<div class="form-group"><label>Type <code id="purgeWord">PURGE ALL</code> to unlock the button</label>' +
      '<input type="text" id="purgeConfirm" data-ops="pe-purge-confirm" oninput="purgeConfirmCheck()" placeholder="PURGE ALL"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-danger" id="purgeRunBtn" data-ops="pe-purge-run" disabled onclick="runPurge()">Run Purge</button>', true);
  purgeConfirmCheck();
}

async function runPurge() {
  const sel = document.getElementById('purgeScope');
  const input = document.getElementById('purgeConfirm');
  const tenantId = sel ? sel.value : '';
  if (((input ? input.value : '') || '').trim().toUpperCase() !== purgeConfirmWord()) {
    toast('Confirmation text does not match', 'error');
    return;
  }
  const btn = document.getElementById('purgeRunBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Purging...'; }
  try {
    const res = await API.post('/private-email/admin/purge/run', tenantId ? { tenant_id: tenantId } : {});
    closeModal();
    toast('Purge complete', 'success');
    showModal('Purge Result', '<pre style="white-space:pre-wrap;font-size:.8rem">' + escapeHtml(JSON.stringify(res, null, 2)) + '</pre>',
      '<button class="btn btn-primary" onclick="closeModal()">Close</button>');
    if (TAB_LOADERS['email-admin']) TAB_LOADERS['email-admin']();
  } catch(e) {
    toast('Purge failed: ' + e.message, 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Run Purge'; }
  }
}
// ── Received mail (2026-11-19) ───────────────────────────────────────────────────────────────────
// MEASURED WHY: the console's mail tab renders domains, mailboxes, auto-replies, keys and the send
// card, and never a single received message — while this account held 78 in
// `private_email_messages` (GET /api/private-email/messages = 200; the counts read reports inbox: 78).
// The page's only other message list reads `/api/messages`, the UNIFIED OUTBOUND table (total 0), so a
// customer's letter had no screen at all. POST /private-email/messages/:id/summarize had no control
// either, though its own doc comment calls it "this button".
//
// Placement: an entry point in the header that opens a list in a modal, then the message in the same
// modal. It is deliberately self-contained — the mail tab repaints from its own awaited reads and
// replaces its container, so anything appended inside it is wiped a moment later (measured).
//
// Rules kept: bodies are rendered as TEXT (escapeHtml + pre-wrap), never as HTML — a customer's mail is
// untrusted input and this page holds a session; and the Summarise control exists only when the counts
// read says `ai_summary` is true, so nobody is offered a button whose route would answer 503.
var peInboxAiSummary = false;

function peEsc(s) { return escapeHtml(String(s == null ? '' : s)); }

// An id inside an HTML attribute that is itself delimited by double quotes: entity-escape the quotes
// and keep only UUID-safe characters, so the attribute cannot be closed early (measured: JSON.stringify
// here produced onclick="peOpenMessage("uuid")", which threw on click).
function peAttrId(id) {
  const safe = String(id == null ? '' : id).replace(/[^A-Za-z0-9-]/g, '');
  return '&quot;' + safe + '&quot;';
}

function peMessageText(m) {
  const plain = String((m && m.body_plain) || '').trim();
  if (plain) return plain;
  return String((m && m.body_html) || '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
}

async function peShowInbox() {
  let list = [];
  try {
    const r = await API.get('/private-email/messages?limit=50');
    list = (r && Array.isArray(r.messages)) ? r.messages : [];
  } catch (e) {
    showModal('Received mail',
      '<div class="danger-text">Could not read the inbox: ' + peEsc((e && e.message) ? e.message : e) + '</div>',
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
    return;
  }
  try {
    const c = await API.get('/private-email/messages/counts');
    peInboxAiSummary = !!(c && c.ai_summary);
  } catch (e) {
    peInboxAiSummary = false;
  }
  if (!list.length) {
    showModal('Received mail',
      '<p style="color:var(--text-secondary)">No received messages yet.</p>',
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
    return;
  }
  const rows = list.map(function (m) {
    const sub = peEsc(m.subject || '(no subject)');
    const from = peEsc(m.from_name || m.from_address || '');
    const when = peEsc(String(m.received_at || '').replace('T', ' ').slice(0, 16));
    return '<div class="config-item" style="cursor:pointer" onclick="peOpenMessage(' + peAttrId(m.id) + ')">' +
      '<div class="config-info"><div class="config-label">' + sub + '</div>' +
      '<div class="config-desc">' + from + (when ? ' \u00b7 ' + when : '') +
      (m.is_read === false ? ' \u00b7 unread' : '') + '</div></div>' +
      '<span class="btn btn-ghost btn-xs">Open</span></div>';
  });
  showModal('Received mail (' + list.length + ')',
    '<p style="font-size:12px;color:var(--text-secondary)">The last ' + list.length +
    ' message(s) this account received. Open one to read it.</p><div class="config-list">' + rows.join('') + '</div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
}

async function peOpenMessage(id) {
  if (!id) return;
  let m = null;
  try {
    const r = await API.get('/private-email/messages/' + encodeURIComponent(id));
    m = (r && r.message) ? r.message : r;
  } catch (e) {
    toast('Could not open that message: ' + ((e && e.message) ? e.message : e), 'error');
    return;
  }
  if (!m || !m.id) { toast('That message could not be read', 'error'); return; }
  const fromName = String(m.from_name || '');
  const fromAddr = String(m.from_address || '');
  const from = fromName && fromAddr ? fromName + ' <' + fromAddr + '>' : (fromAddr || fromName);
  const when = String(m.received_at || '').replace('T', ' ').slice(0, 16);
  const meta = [from, when, m.to_address ? ('to ' + String(m.to_address)) : '']
    .filter(function (x) { return !!x; }).join(' \u00b7 ');
  const body = peMessageText(m) || '(this message has no readable text)';
  const html =
    '<div style="font-size:12px;color:var(--text-secondary);margin-bottom:10px">' + peEsc(meta) + '</div>' +
    '<div style="white-space:pre-wrap;max-height:50vh;overflow:auto">' + peEsc(body) + '</div>' +
    '<div id="peSummary" style="margin-top:12px"></div>';
  const footer =
    '<button class="btn btn-ghost" onclick="peShowInbox()">Back</button>' +
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    (peInboxAiSummary ? '<button class="btn btn-primary" id="peSummariseBtn">Summarise this message</button>' : '');
  showModal(peEsc(m.subject || '(no subject)'), html, footer, true);
  const b = document.getElementById('peSummariseBtn');
  if (b) b.addEventListener('click', function () { peSummariseMessage(String(m.id), b); });
}

// The server's own sentence is shown verbatim: "AI summaries need an AI provider key …" and
// "This message has no text to summarise." are both written for the operator.
async function peSummariseMessage(id, btn) {
  const out = document.getElementById('peSummary');
  if (btn) btn.disabled = true;
  if (out) out.innerHTML = '<div style="font-size:12px;color:var(--text-secondary)">Summarising\u2026</div>';
  try {
    const r = await API.post('/private-email/messages/' + encodeURIComponent(id) + '/summarize', {});
    const s = (r && r.summary) ? String(r.summary) : '';
    if (out) {
      out.innerHTML = s
        ? '<div class="card"><div class="card-body"><div style="font-size:11px;text-transform:uppercase;color:var(--text-secondary);margin-bottom:6px">Summary</div><div style="white-space:pre-wrap">' + peEsc(s) + '</div></div></div>'
        : '<div style="color:#b45309">The summariser answered with nothing, so there is no summary to show.</div>';
    }
  } catch (e) {
    if (out) out.innerHTML = '<div class="danger-text">' + peEsc((e && e.message) ? e.message : e) + '</div>';
  } finally {
    if (btn) btn.disabled = false;
  }
}

// One entry point, installed once the console has painted a header (bounded retries).
function peInstallInboxButton(n) {
  n = n || 0;
  if (document.getElementById('peInboxBtn')) return;
  const host = document.querySelector('.topbar') || document.querySelector('header') ||
               document.querySelector('.header') || document.querySelector('.topbar-actions');
  if (!host) { if (n < 40) setTimeout(function () { peInstallInboxButton(n + 1); }, 250); return; }
  const b = document.createElement('button');
  b.id = 'peInboxBtn';
  b.className = 'btn btn-ghost btn-sm';
  b.type = 'button';
  b.title = 'Read the mail this account has received';
  b.textContent = '\uD83D\uDCEC Received mail';
  b.addEventListener('click', function () { peShowInbox(); });
  host.appendChild(b);
}
if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', function () { peInstallInboxButton(0); });
} else {
  peInstallInboxButton(0);
}

// ── Private Email tab: domains, mailboxes, auto-replies, send, support box ─────
const PE = { domains: [], boxes: [], autoReplies: [], support: null, keys: [], keysError: null, planNote: '', available: true, transport: null };
// The mail client's own host. The vhost (/opt/swift/nginx/sites/mail-coreswift.conf) proxies /api/ to
// THIS same container, so a customer signs in once and reads the same mail here and in the CRM; the
// per-customer branded name (inbox.<their domain>) only answers once THEY finish the CNAME, so the
// button in the Mailboxes list always points at the name that works today.
const MAIL_CLIENT_URL = 'https://inbox.coreswiftcrm.com/';

/* SESSION HANDOFF TO THE MAIL CLIENT (2026-11-20). The mailboxes card says "Open inbox opens the mail
   client where you read and answer what arrives" and the guide says the chosen address travels in the
   URL — but the button carried neither the session nor the address: the customer landed on a login
   form with a password they saw once, in the welcome email. Rewrite the href on the way out with the
   mailbox's own address (?address=) and the SAME session in the URL FRAGMENT (#token=...). A fragment is
   never sent to a server, so the token cannot land in an nginx access log or a Referer header; the mail
   client stores it as its own session and strips it before its first render. DELEGATED, capture phase,
   because the mailbox table is re-rendered after every add/edit. */
document.addEventListener('click', function (ev) {
  var a = ev.target && ev.target.closest ? ev.target.closest('a[href^="https://inbox.coreswiftcrm.com"]') : null;
  if (!a) return;
  var t = '';
  try { t = localStorage.getItem('crm_token') || ''; } catch (e) {}
  var addr = '';
  try {
    var tr = a.closest('tr');
    var code = tr && tr.querySelector('code');
    if (code) addr = (code.textContent || '').trim();
  } catch (e) {}
  var u = 'https://inbox.coreswiftcrm.com/' + (addr ? '?address=' + encodeURIComponent(addr) : '');
  if (t) u += '#token=' + encodeURIComponent(t);
  a.href = u;
}, true);

function inboxShell() {
  return pageHeader('Private Email', 'Send from your own domains, auto-reply, and turn forwarded mail into tickets',
    '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'integrations\')">🔑 Mail provider keys</button>') +
    '<div id="pePlan"><div class="loading-wrap"><div class="spinner"></div> Loading your plan and limits...</div></div>' +
    '<br>' +
    '<div id="peTransport"><div class="loading-wrap"><div class="spinner"></div> Loading mail transport...</div></div>' +
    '<br>' +
    '<div id="peSupport"><div class="loading-wrap"><div class="spinner"></div> Loading support box...</div></div>' +
    '<br><div id="peDomains"><div class="loading-wrap"><div class="spinner"></div> Loading domains...</div></div>' +
    '<div id="peRelay" style="margin-top:16px"></div>' +
    '<br><div id="peBoxes"></div>' +
    // EVERY MESSAGE, WHICHEVER ADDRESS IT CAME TO (David, 2026-11-15). This panel is the reason the work
    // order exists: mail to info@ and david@ was stored and then invisible, because the only place mail
    // surfaced was as a ticket. Rows are never filtered by ticket state — the tag says which it is.
    '<br><div id="peAuto"><div class="loading-wrap"><div class="spinner"></div> Loading auto-replies...</div></div>' +
    '<br><div id="peSend"></div>';
}

// ── Mail transport banner (t_d9d6120a) ─────────────────────────────────────────
// Which transport carries THIS workspace's mail, straight from GET /api/comms/providers. The
// delivery path resolves the transport from the same two stores, so this panel cannot name one the
// send path would not use. "none" is rendered as an explicit error: without it, messages are
// queued and then fail permanently without the workspace ever finding out.
function peTransportCard(t) {
  if (!t) return icErr('Mail transport unknown', 'the provider panel returned no transport block, so it cannot say where your mail goes.');
  var dom = escapeHtml(t.domain || ''), from = escapeHtml(t.from || '');
  if (t.source === 'tenant') {
    return card('<span class="badge badge-success">your domain</span> Mail transport',
      '<p style="margin:0">Mail from this account leaves on <code>' + dom + '</code>, sent as <code>' + from + '</code>' +
      (t.byok_source === 'private_email_domains'
        ? ' &mdash; the verified domain you added in this tab.'
        : ' &mdash; the provider domain saved in your provider settings.') +
      ' The transport is decided per message, from this same configuration.</p>');
  }
  if (t.source === 'platform') {
    return card('<span class="badge badge-warning">platform mail transport</span> Mail transport',
      '<p style="margin:0">Mail from this account leaves on the <b>platform mail transport</b> as <code>' + from +
      '</code>, not on a domain you own, so it is the platform (not your brand) that receivers see. ' +
      'Add your own domain below &mdash; Mailgun has to report it as <b>verified</b> &mdash; and mail will leave on your domain instead.</p>');
  }
  return icErr('No mail transport: email cannot be delivered from this account',
    'Nothing is configured to carry this account\u2019s mail, so any message queued now fails permanently. Add a provider domain in this tab before sending.');
}

// ── Plan and limits card (the console's view of mailbox-status) ────────────────
// Every number here comes from GET /api/private-email/mailbox-status, the same read the send path
// makes its own decisions from — so this card cannot promise a limit the server does not enforce.
function pePlanMb(bytes) {
  if (bytes == null) return '—';
  var mb = bytes / (1024 * 1024);
  if (mb >= 1024) return (mb / 1024).toFixed(mb >= 10240 ? 0 : 1) + ' GB';
  return (mb < 10 ? mb.toFixed(1) : String(Math.round(mb))) + ' MB';
}

function pePlanCard(st, domainCount) {
  if (!st) {
    return icErr('Could not read your mailbox plan and limits',
      'the mailbox status endpoint returned no answer, so the limits cannot be shown.');
  }
  var sendBadge = st.can_send
    ? '<span class="badge badge-success">sending allowed</span>'
    : '<span class="badge badge-error">sending blocked</span>';
  var sendLine;
  if (st.can_send) {
    sendLine = 'This account can send mail.';
  } else if (st.plan_sells_sending === false) {
    sendLine = 'Your plan does not sell sending, so mail is receive-only. Upgrade to send from your own domain.';
  } else {
    sendLine = escapeHtml(st.send_blocked_reason || 'This account cannot send mail right now.');
  }
  var cap = st.send_cap_per_day;
  var sendUse = String(st.sent_last_24h == null ? 0 : st.sent_last_24h) +
    (cap ? ' of ' + escapeHtml(String(cap)) + ' sent in the last 24 hours'
         : ' sent in the last 24 hours — your plan has no daily cap');
  var pct = Math.max(0, Math.min(100, Number(st.storage_percent || 0)));
  var colour = st.storage_level >= 100 ? 'var(--error,#dc2626)'
    : (st.storage_level > 0 ? 'var(--warning,#d97706)' : 'var(--success,#16a34a)');
  var storageLine = pePlanMb(st.storage_used_bytes) + ' of ' + pePlanMb(st.storage_quota_bytes) +
    ' used (' + Math.round(pct) + '%)' +
    '<div style="height:6px;background:var(--border,#e5e7eb);border-radius:3px;overflow:hidden;margin:6px 0 2px">' +
    '<div style="height:100%;width:' + pct + '%;background:' + colour + '"></div></div>' +
    (st.attachments_accepted === false
      ? '<div style="color:var(--error,#dc2626);font-size:12px">Storage is full — new attachments are refused until space frees up.</div>'
      : '');
  var rows = [
    ['Sending', sendBadge + ' <span style="color:var(--text-secondary)">' + sendLine + '</span>'],
    ['Today', sendUse],
    ['Storage', storageLine],
    ['Mail kept', escapeHtml(st.retention_sentence || '—')],
    ['Mailboxes', escapeHtml(String((st.mailboxes || []).length)) + ' of ' +
      (st.mailbox_limit == null ? 'unlimited' : escapeHtml(String(st.mailbox_limit)))],
    ['Domains', escapeHtml(String(domainCount == null ? 0 : domainCount)) + ' of ' +
      (st.domain_limit == null ? 'unlimited' : escapeHtml(String(st.domain_limit)))]
  ];
  if (st.on_trial) {
    var trial = st.days_left == null ? 'on trial' : escapeHtml(String(st.days_left)) + ' day(s) left';
    if (st.trial_ends_at) trial += ' — ends ' + escapeHtml(String(st.trial_ends_at).slice(0, 10));
    rows.splice(1, 0, ['Trial', trial]);
  }
  var table = '<table class="data-table" style="width:100%"><tbody>' + rows.map(function (r) {
    return '<tr><th style="text-align:left;white-space:nowrap;vertical-align:top;padding:6px 12px 6px 0">' +
      r[0] + '</th><td style="padding:6px 0">' + r[1] + '</td></tr>';
  }).join('') + '</tbody></table>';
  return card('📊 Your mailbox plan and limits', table);
}

async function loadInboxTab() {
  const el = document.getElementById('peDomains');
  if (!el) return;
  const peSupportEl = document.getElementById('peSupport');
  const peBoxesEl = document.getElementById('peBoxes');
  const peAutoEl = document.getElementById('peAuto');
  const peSendEl = document.getElementById('peSend');
  let domains = [], boxes = [], auto = [], support = null, errs = {};
  try { const d = await API.get('/private-email/domains'); domains = Array.isArray(d) ? d : ((d && (d.items || d.domains)) || []); }
  catch (e) { errs.domains = e.message; }
  try { const d = await API.get('/private-email/boxes'); boxes = Array.isArray(d) ? d : ((d && (d.items || d.boxes)) || []); }
  catch (e) { errs.boxes = e.message; }
  try { const d = await API.get('/private-email/auto-replies'); auto = Array.isArray(d) ? d : ((d && (d.items || d.auto_replies)) || []); }
  catch (e) { errs.autoReplies = e.message; }
  try { support = await API.get('/private-email/support-box'); } catch (e) { errs.support = e.message; }
  // The saved-key store is where a domain's credential can live by reference; read it here so the
  // tab can show a key that exists but cannot be opened (t_72f0bc83).
  let keys = [], keysErr = null;
  try { const d = await API.get('/private-email/keys'); keys = Array.isArray(d) ? d : ((d && (d.items || d.keys)) || []); }
  catch (e) { keysErr = e.message; }
  PE.domains = domains; PE.boxes = boxes; PE.autoReplies = auto; PE.support = support;
  PE.keys = keys; PE.keysError = keysErr;
  // Which transport will carry this account's mail (t_d9d6120a). Read from the same endpoint the
  // delivery path's decision comes from, so this panel cannot promise a transport the send path
  // would not use.
  let transport = null, transportErr = null;
  try { transport = await API.get('/comms/providers'); }
  catch (e) { transportErr = e.message; }
  PE.transport = (transport && transport.email_transport) ? transport.email_transport : null;
  // The plan and the limits under it. /private-email/mailbox-status is the console's own read: the
  // send path consults the same function for can_send / the daily cap, so the card below cannot
  // show a limit the server does not enforce. A failed read paints an error, never a clean sheet.
  const planEl = document.getElementById('pePlan');
  // Read ONCE, above the plan card, and used again by the Mailboxes card below: the create-inbox
  // button and the plan card must not be able to disagree about how many inboxes the plan allows.
  let planStatus = null, planErr = null;
  try { planStatus = await API.get('/private-email/mailbox-status'); }
  catch (e) { planErr = e.message; }
  if (planEl) {
    planEl.innerHTML = planErr
      ? icErr('Could not read your mailbox plan and limits', planErr)
      : pePlanCard(planStatus, domains.length);
  }

  const transportEl = document.getElementById('peTransport');
  if (transportEl) {
    transportEl.innerHTML = transportErr
      ? icErr('Could not read which transport carries your mail', transportErr)
      : peTransportCard(PE.transport);
  }

  if (errs.support) peSupportEl.innerHTML = icErr('Could not read the support box', errs.support);
  else {
    const on = !!(support && support.configured);
    peSupportEl.innerHTML = card('🎫 Support box &rarr; tickets',
      '<p style="color:var(--text-secondary);margin:0">' + (on
        ? 'Mail forwarded to <code>' + escapeHtml(support.email_address || '') + '</code> becomes a support ticket automatically.' +
          (support.forwarding_instructions ? '<br>' + escapeHtml(support.forwarding_instructions) : '')
        : 'No support box yet. Pick one of this account\'s mailboxes and forwarding to it will open tickets automatically.') + '</p>',
      '<button class="btn btn-primary btn-sm" onclick="peOpenSupportBox()">' + (on ? 'Change support box' : 'Set support box') + '</button>');
  }

  if (errs.domains) el.innerHTML = icErr('Could not read your domains', errs.domains);
  else {
    const rows = PE.domains.map(d => [
      '<code>' + escapeHtml(d.domain || '') + '</code>',
      escapeHtml(d.label || '—'),
      escapeHtml(d.provider_type || 'mailgun'),
      peReceivingCell(d),
      peVerifyCell(d),
      peCatchAllCell(d),
      peCredentialCell(d),
      peInboundCell(d)
    ]);
    el.innerHTML = card('🌐 Domains you send from',
      '<p style="color:var(--text-secondary);margin:0">Each domain is the provider-level identity CoreSwift sends and receives with. Credentials are per account, never a platform default.</p>',
      '<button class="btn btn-primary btn-sm" onclick="peOpenAddDomain()">+ Add domain</button>') +
      dataTable(['Domain', 'Label', 'Sending', 'Receiving', 'Verification', 'Catch-all', 'Credential', 'Inbound mail'], rows,
        'No domains on this account yet.') + peKeysCard();
  }

  // ── Mailboxes: the list a customer works from, the door into the mail client, and the create
  // button the plan and the domain's own verification decide ─────────────────────────────────
  // Every control here is an EXISTING route: GET /api/private-email/boxes, POST
  // /api/private-email/boxes ({domain_id, local_part}) and GET /api/private-email/domains/:id/records,
  // whose `can_create_mailbox` is the SERVER's own answer to "may this domain carry an inbox yet".
  // The cap comes from /private-email/mailbox-status — the same read the plan card renders — so this
  // button cannot offer an inbox the plan would refuse to provision.
  const verifiedDomains = (PE.domains || []).filter(function (d) { return !!d.verified; });
  const boxLimit = (planStatus && planStatus.mailbox_limit != null) ? Number(planStatus.mailbox_limit) : null;
  const boxCount = (planStatus && Array.isArray(planStatus.mailboxes)) ? planStatus.mailboxes.length : PE.boxes.length;
  const atLimit = boxLimit != null && boxCount >= boxLimit;
  let boxesAction = '';
  let boxesFoot = '';
  if (atLimit) {
    boxesAction = '<button class="btn btn-ghost btn-sm" onclick="openUpgradeModal()">Upgrade for more inboxes</button>';
    boxesFoot = '<p style="color:var(--text-secondary);margin:10px 0 0">Your plan includes ' +
      escapeHtml(String(boxLimit)) + ' inbox' + (boxLimit === 1 ? '' : 'es') + ' and ' +
      (boxCount === boxLimit ? 'all of them are' : 'they are all') + ' in use. ' +
      '<a href="#" onclick="openUpgradeModal();return false;">Upgrade your plan</a> to add another — ' +
      'existing inboxes keep working either way.</p>';
  } else if (!verifiedDomains.length) {
    boxesFoot = '<p style="color:var(--text-secondary);margin:10px 0 0">A new inbox needs a <b>verified</b> domain. ' +
      'Add a domain above, add the DNS records it lists, then press <b>Re-check</b> — the create button appears as soon as a domain is verified.</p>';
  } else {
    boxesAction = '<button class="btn btn-primary btn-sm" onclick="peOpenNewBox()">+ New inbox</button>';
  }
  peBoxesEl.innerHTML = card('📬 Mailboxes',
    '<p style="color:var(--text-secondary);margin:0">A mailbox is an address on one of your domains. Outbound mail can only be sent FROM a mailbox; <b>Open inbox</b> opens the mail client where you read and answer what arrives.</p>',
    boxesAction) +
    dataTable(['Address', 'Local part', 'Status', 'Forwarding', 'Receiving', 'Actions'],
      PE.boxes.map(b => [
        '<code>' + escapeHtml(b.email_address || '') + '</code>',
        escapeHtml(b.local_part || ''),
        b.status === 'active' ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">' + escapeHtml(b.status || '') + '</span>',
        b.forwarding_enabled ? 'on' : 'off',
        // HOW THIS ADDRESS RECEIVES (kanban t_19c299dd). A mailbox on an ordinary SMTP server has
        // no webhook, so without this column it looked identical to one that receives.
        (b.inbound_mode === 'imap'
          ? '<span class="badge badge-success">my IMAP mailbox</span>' +
            (b.imap_last_error ? ' <span class="badge badge-warning" title="' + escapeHtmlAttr(b.imap_last_error) + '">last poll failed</span>' : '')
          : '<span class="badge badge-muted">provider webhook</span>'),
        (b.status === 'active'
          ? '<a class="btn btn-ghost btn-xs" href="' + escapeHtmlAttr(MAIL_CLIENT_URL) + '" target="_blank" rel="noopener">Open inbox ↗</a> '
          : '') +
        '<button class="btn btn-ghost btn-xs" onclick="peOpenInbound(\'' + b.id + '\')">Receive</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="peEditBox(\'' + b.id + '\')">Edit</button>' +
        (b.status === 'active'
          ? ' <button class="btn btn-ghost btn-xs" onclick="peDeactivateBox(\'' + b.id + '\')">Deactivate</button>'
          : '')
      ]),
      'No mailboxes yet — add a domain first.') + boxesFoot;

  if (errs.autoReplies) peAutoEl.innerHTML = icErr('Could not read auto-replies', errs.autoReplies);
  else {
    peAutoEl.innerHTML = card('↩️ Auto-replies',
      '<p style="color:var(--text-secondary);margin:0">Automatic answers for inbound mail on one of your domains.</p>',
      '<button class="btn btn-primary btn-sm" onclick="peOpenAutoReply()">+ New auto-reply</button>') +
      dataTable(['Name', 'Trigger', 'Subject', 'Delay', 'Active', 'Actions'],
        PE.autoReplies.map(a => [
          escapeHtml(a.name || ''),
          escapeHtml(a.trigger_type || '') + (a.trigger_value ? ': ' + escapeHtml(a.trigger_value) : ''),
          escapeHtml(a.subject || '—'),
          escapeHtml(String(a.delay_minutes == null ? 0 : a.delay_minutes)) + ' min',
          a.is_active ? '<span class="badge badge-success">on</span>' : '<span class="badge badge-muted">off</span>',
          '<button class="btn btn-ghost btn-xs" onclick="peEditAutoReply(\'' + a.id + '\')">Edit</button>' +
          ' <button class="btn btn-ghost btn-xs" onclick="peDeleteAutoReply(\'' + a.id + '\')">Delete</button>'
        ]),
        'No auto-replies yet.');
  }

  const activeBoxes = PE.boxes.filter(b => b.status === 'active')
    .map(b => '<option value="' + escapeHtmlAttr(b.email_address) + '">' + escapeHtml(b.email_address) + '</option>').join('');
  // Keep a half-typed message alive across a re-render. Every control on this panel reloads the tab
  // (catch-all, credential, re-check), and rebuilding the send form used to blank the subject and
  // body mid-sentence — a one-click switch discarding what the customer had typed on the same screen.
  const draft = {};
  ['peFrom', 'peTo', 'peSubject', 'peBody'].forEach(function (id) {
    const el = document.getElementById(id);
    if (el) draft[id] = el.value;
  });
  peSendEl.innerHTML = card('✉️ Send from your domain',
    (activeBoxes ? '' : '<p style="color:var(--text-secondary)">No active mailbox on this account yet, and outbound mail must be sent FROM one.</p>') +
    '<div class="form-group"><label for="peFrom">From</label><select id="peFrom">' + (activeBoxes || '<option value="">no mailboxes</option>') + '</select></div>' +
    '<div class="form-group"><label>To</label><input type="text" id="peTo" placeholder="lead@example.com" autocomplete="off"></div>' +
    '<div class="form-group"><label for="peSubject">Subject</label><input type="text" id="peSubject" autocomplete="off"></div>' +
    '<div class="form-group"><label for="peBody">Body</label><input type="text" id="peBody" autocomplete="off"></div>',
    '<button class="btn btn-primary btn-sm" id="peSendBtn"' + (activeBoxes ? '' : ' disabled') + '>Send email</button>');
  const sb = document.getElementById('peSendBtn');
  if (sb) sb.addEventListener('click', peSend);
  Object.keys(draft).forEach(function (id) {
    const el = document.getElementById(id);
    if (el && draft[id]) el.value = draft[id];
  });
}

// ── Credential health: a stored key nobody can open must not read as configured ────────────────
// The server decides credential_status / key_status by OPENING the stored ciphertext, never from its
// shape (t_72f0bc83): 'usable' | 'unreadable' | 'empty' | 'missing'. Before this, a row that exists
// but cannot be opened rendered exactly like a healthy one, and the only symptom was a failed send.
function peCredentialCell(d) {
  const s = d.credential_status;
  if (s === 'usable') return '<span class="badge badge-success">readable</span>';
  if (s === 'unreadable') {
    return '<span class="badge badge-error">re-enter key</span> ' +
      '<button class="btn btn-primary btn-xs" onclick="peReenterDomainKey(\'' + d.id + '\')">Re-enter</button>';
  }
  if (s === 'empty') return '<span class="badge badge-warning">empty key</span>';
  return '<span class="badge badge-muted">no key</span>';
}

// ── Catch-all switch (kanban t_5e47191a) ──────────────────────────────────────────────────────
// The column used to be display-only: PATCH /api/private-email/domains/:id accepted
// {catch_all_enabled} and the plan gate answered correctly, but NO shipped surface sent it, so a
// customer who bought catch-all had to call the API. This cell is that missing screen: it reads the
// row's own value and offers the opposite state.
//
// The SERVER is the only judge of the entitlement. On refusal (a free/starter workspace answers 400)
// the toast prints the server's sentence VERBATIM — the plan it names AND its price are read from
// the plan catalogue by the server — instead of a client-side guess about which plans sell it, so
// the copy cannot drift from
// the gate. The success message is only shown when the returned row really carries the new value.
function peCatchAllCell(d) {
  // The stored switch is NOT the entitlement (kanban t_6b54961b). Catch-all is sold by the plan,
  // and the inbound router asks the plan at the moment a delivery needs it, so an account that
  // enabled it and was then moved to a plan that does not sell it keeps this switch remembered
  // while every unmatched delivery is refused. The server reports exactly that state as
  // catch_all_off_plan, and painting "on" there would promise mail the router is dropping — the
  // panel has to say what is actually true, and the server's hint names the one remedy.
  const on = !!d.catch_all_enabled;
  if (d.catch_all_off_plan) {
    // The remembered switch is still a customer setting, so it stays visible and clearable: "Clear"
    // writes catch_all_enabled=false (the server only gates the =true arm), which forgets the
    // preference instead of leaving a value the panel shows and the router ignores.
    return '<span class="badge badge-warning">off — not on your plan</span>' +
      ' <button class="btn btn-ghost btn-xs" title="Forget the remembered catch-all switch"' +
      ' onclick="peToggleCatchAll(\'' + d.id + '\', false)">Clear</button>' +
      (d.catch_all_hint
        ? '<div style="font-size:11px;color:var(--text-secondary);margin-top:2px">' + escapeHtml(d.catch_all_hint) + '</div>'
        : '');
  }
  return (on
      ? '<span class="badge badge-success">on</span>'
      : '<span class="badge badge-muted">off</span>') +
    ' <button class="btn btn-ghost btn-xs" onclick="peToggleCatchAll(\'' + d.id + '\', ' + (on ? 'false' : 'true') + ')">' +
    (on ? 'Disable' : 'Enable catch-all') + '</button>';
}

async function peToggleCatchAll(domainId, next) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const dom = d.domain || 'this domain';
  const btns = document.querySelectorAll('[onclick*="peToggleCatchAll(\'' + domainId + '\'"]');
  Array.prototype.forEach.call(btns, function (b) { b.disabled = true; });
  try {
    const r = await API.patch('/private-email/domains/' + encodeURIComponent(domainId),
      { catch_all_enabled: next });
    const got = !!(r && r.catch_all_enabled);
    if (got === next) {
      // Catch-all only DELIVERS if this domain's inbound receiver is armed: without the webhook
      // signing key, POST /api/v1/webhooks/mailgun/inbound refuses every delivery (t_fbd607a7) and
      // the row beside this button says so. Promising "it now lands in your account" while the
      // same row reads "no key — inbound refused" would be a false confirmation.
      const armed = !!(r && r.webhook_signing_key_status === 'usable');
      if (next && !armed) {
        toast('Catch-all on — but this domain has no inbound signing key, so deliveries are still ' +
          'refused. Set the key in the Inbound mail column to start receiving.', 'error');
      } else {
        toast(next
          ? 'Catch-all on — mail to an address that does not exist on ' + dom + ' now lands in this account'
          : 'Catch-all off — mail to an unknown address on ' + dom + ' is now refused', 'success');
      }
    } else {
      toast('Saved, but the server reports catch-all ' + (got ? 'on' : 'off') + ' for ' + dom,
        got ? 'success' : 'error');
    }
    await loadInboxTab();
  } catch (e) {
    // A 400 here is the plan gate's own refusal sentence; print it as the server wrote it.
    toast(e.message, 'error');
    Array.prototype.forEach.call(btns, function (b) { b.disabled = false; });
  }
}

// ── Inbound mail: the domain's Mailgun WEBHOOK SIGNING KEY (kanban t_fbd607a7) ─────────────────
// POST /api/v1/webhooks/mailgun/inbound authenticates a delivery with the domain's Mailgun webhook
// signing key (HMAC-SHA256(key, timestamp + token), sent as timestamp/token/signature). Mailgun
// presents no session and cannot carry an internal key, so this signature IS the receiver's only
// credential — and since t_7f134e77 the receiver REFUSES every delivery it cannot authenticate,
// including one for a domain with no key configured. Until this cell existed there was no surface
// anywhere that could write the column, so an account that set up private email received nothing
// and had no way to arm its own receiver.
// The server reports presence + LENGTH only (it opens the stored ciphertext to decide
// `usable | unreadable | missing`); the value is sealed at rest and never echoed back here — the
// same posture as the Mailgun API key field.
// HOW THIS DOMAIN RECEIVES — a choice of its own, not a consequence of how it sends (kanban
// t_04db9228). Only the receivers that exist in this build are offered: Mailgun, SendGrid, or
// nowhere. Switching never touches sending and never deletes mail; the server refuses a switch to
// Mailgun without its signing key, and its sentence is shown verbatim.
function peReceivingCell(d) {
  const cur = d.inbound_provider || 'mailgun';
  const label = cur === 'sendgrid' ? 'SendGrid' : (cur === 'none' ? 'nowhere' : 'Mailgun');
  const opts = [['mailgun', 'Mailgun'], ['sendgrid', 'SendGrid'], ['none', 'Nowhere (send only)']]
    .map(function (o) {
      return '<option value="' + o[0] + '"' + (o[0] === cur ? ' selected' : '') + '>' + o[1] + '</option>';
    }).join('');
  return '<span class="badge ' + (cur === 'none' ? 'badge-muted' : 'badge-success') + '">' + label + '</span> '
    + '<select aria-label="Receiving provider for ' + escapeHtmlAttr(d.domain || 'this domain') + '" onchange="peSetReceiving(\'' + d.id + '\', this.value)" style="max-width:150px;margin-left:6px">'
    + opts + '</select>';
}

async function peSetReceiving(domainId, value) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  try {
    const r = await API.patch('/private-email/domains/' + domainId, { receiving_provider: value });
    toast(value === 'none'
      ? 'Mail to ' + (d.domain || 'this domain') + ' will not arrive here any more. Sending is unchanged.'
      : 'Receiving through ' + (value === 'sendgrid' ? 'SendGrid' : 'Mailgun') + ' — sending is unchanged.', 'success');
    if (value === 'sendgrid') {
      toast('Open DNS records on this domain for the MX row and the Inbound Parse address to paste into SendGrid.', 'info');
    }
    return r;
  } catch (e) {
    toast(e.message || 'Could not change the receiving provider', 'error');
  } finally {
    if (typeof loadInboxTab === 'function') loadInboxTab();
  }
}

function peInboundCell(d) {
  // A SendGrid receiver is armed in the customer's own SendGrid account, not by a key here, so the
  // Mailgun signing-key verdict would be a lie on such a domain (and "inbound refused" would be
  // false: mail is arriving).
  if ((d.inbound_provider || 'mailgun') === 'sendgrid') {
    return '<span class="badge badge-success">SendGrid Inbound Parse</span> '
      + '<button class="btn btn-ghost btn-xs" onclick="peShowDomainRecords(\'' + d.id + '\')">DNS records</button>';
  }
  if ((d.inbound_provider || 'mailgun') === 'none') {
    return '<span class="badge badge-muted">send only — nothing arrives</span>';
  }
  const s = d.webhook_signing_key_status;
  const badge = s === 'usable'
    ? '<span class="badge badge-success">signing key set</span>'
    : s === 'unreadable'
      ? '<span class="badge badge-error">key unreadable</span>'
      : '<span class="badge badge-warning">no key — inbound refused</span>';
  const len = s === 'usable'
    ? ' <span style="color:var(--text-muted)">(' + escapeHtml(String(d.webhook_signing_key_length || 0)) + ' chars)</span>'
    : '';
  return badge + len + ' <button class="btn btn-ghost btn-xs" onclick="peWebhookKey(\'' + d.id + '\')">' +
    (s === 'usable' ? 'Rotate' : 'Set key') + '</button>';
}

// The modal that arms (or disarms) the receiver. Rotate = paste a new key; "Turn inbound off" =
// explicit JSON null, which is the ONLY way to clear the column (an empty input means "leave the
// stored key alone" — see UpdateDomainRequest::webhook_signing_key). Both answers are read back
// from the server's own verdict (`webhook_signing_key_status`), never assumed.
function peWebhookKey(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const set = d.webhook_signing_key_status === 'usable';
  const dom = d.domain || 'this domain';
  showModal('Inbound webhook signing key — ' + dom,
    '<p style="color:var(--text-secondary)">This is the key Mailgun signs the inbound deliveries it forwards to this domain with. Copy it from Mailgun: <b>Send &rarr; Domains &rarr; ' + escapeHtml(dom) +
    ' &rarr; Webhook signing key</b>. CoreSwift verifies that signature before a delivery becomes a contact or a ticket, so the stored value has to match that domain&rsquo;s key exactly.</p>' +
    '<p style="color:var(--text-secondary)"><b>Without a key, inbound mail for this domain is refused.</b> A delivery CoreSwift cannot authenticate is answered 401 and creates nothing &mdash; no contact, no ticket, no event. A domain you only send from can stay unset.</p>' +
    (set
      ? '<p style="color:var(--text-secondary)">A key is stored (' + escapeHtml(String(d.webhook_signing_key_length || 0)) + ' characters). It is never shown again: paste a new one to rotate it, or turn inbound off to clear it.</p>'
      : '') +
    '<div class="form-group"><label>' + (set ? 'New signing key (paste to rotate)' : 'Webhook signing key') + '</label>' +
    '<input type="password" id="peWhKey" autocomplete="new-password" placeholder="paste the webhook signing key">' +
    '<span class="form-hint">Stored encrypted on this account, never echoed back. What is stored is what the signature is checked against.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peWhSave">Save key</button>' +
    (set ? '<button class="btn btn-secondary" id="peWhClear">Turn inbound off</button>' : ''));
  const save = document.getElementById('peWhSave');
  const clear = document.getElementById('peWhClear');
  if (save) save.addEventListener('click', async function () {
    const v = String(document.getElementById('peWhKey').value || '').trim();
    if (!v) { toast('Paste the domain\'s webhook signing key from Mailgun, or press Cancel', 'error'); return; }
    save.disabled = true;
    if (clear) clear.disabled = true;
    await peWebhookPatch(domainId, save, clear, { webhook_signing_key: v },
      'Signing key saved — inbound mail for this domain can now be authenticated',
      'Saved, but the server still cannot open the stored key');
  });
  if (clear) clear.addEventListener('click', async function () {
    clear.disabled = true;
    if (save) save.disabled = true;
    await peWebhookPatch(domainId, save, clear, { webhook_signing_key: null },
      'Inbound turned off — deliveries for this domain are refused until a key is set again',
      'The server did not clear the key');
  });
}

async function peWebhookPatch(domainId, save, clear, body, okMsg, badMsg) {
  try {
    const r = await API.patch('/private-email/domains/' + encodeURIComponent(domainId), body);
    closeModal();
    const want = body.webhook_signing_key === null ? 'missing' : 'usable';
    const got = r && r.webhook_signing_key_status;
    if (got === want) {
      toast(okMsg, 'success');
    } else if (got === 'unreadable') {
      toast(badMsg, 'error');
    } else {
      toast('Saved — inbound mail for this domain is now ' + (got === 'usable' ? 'authenticated' : 'refused'), got === 'usable' ? 'success' : 'error');
    }
    await loadInboxTab();
  } catch (e) {
    toast('Could not save the signing key: ' + e.message, 'error');
    if (save) save.disabled = false;
    if (clear) clear.disabled = false;
  }
}

// ── Verification re-check (t_f02ade57) ────────────────────────────────────────────────────────
// A domain added while Mailgun still reported it unverified stays `verified=false` until something
// asks Mailgun again. Only a `verified` row carries this account's mail, so without a re-check the
// customer would have to re-paste an API key that was never wrong to get mail onto a domain Mailgun
// had already activated. The server decides: Mailgun's own `state` is the verdict, never this page.
function peVerifyCell(d) {
  const badge = d.verified
    ? '<span class="badge badge-success">verified</span>'
    : '<span class="badge badge-warning">pending DNS</span>';
  return badge
    + ' <button class="btn btn-ghost btn-xs" onclick="peRecheckDomain(\'' + d.id + '\')" title="Ask Mailgun again for this domain">Re-check</button>'
    // The records checklist (kanban t_2b371936). GET /api/private-email/domains/:id/records was
    // reachable ONLY from the first-run setup page, which the Inbox tab renders while the workspace
    // has no mailbox — so every established customer (the ones adding a SECOND domain) had no way to
    // see the DNS values a new domain needs. This is that door, on the row that owns the domain.
    + ' <button class="btn btn-ghost btn-xs" onclick="peShowDomainRecords(\'' + d.id + '\')" title="The DNS records this domain needs">DNS records</button>';
}

// GET /api/private-email/domains/:id/records, on demand, for ANY domain of the account.
//
// The values come from the customer's own mail provider (never a hardcoded DKIM), grouped the way
// the provider reports them, each with a working Copy button and the same Active / Waiting / Needs
// attention vocabulary the setup page uses. A provider that refuses is shown as its own sentence
// where the list would be — never an empty table the customer reads as "nothing to add".
async function peShowDomainRecords(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const name = d.domain || 'this domain';
  window.showModal('DNS records for ' + escapeHtml(name),
    '<div id="peRecBody"><div class="loading-wrap"><div class="spinner"></div> Reading from your mail provider...</div></div>',
    '<button class="btn btn-ghost danger-text" onclick="peRemoveDomain(\'' + domainId + '\')" style="margin-right:auto">Remove this domain</button>'
    + '<button class="btn btn-secondary" onclick="closeModal()">Close</button>');
  const body = document.getElementById('peRecBody');
  if (!body) return;
  const statusCell = function (x) {
    if (x.valid === true) return '<span class="badge badge-success">Active</span>';
    if (x.attention) return '<span class="badge badge-warning">Needs attention</span>';
    if (x.valid === false) return '<span class="badge badge-warning">Waiting</span>';
    return '<span class="badge badge-muted">Add this</span>';
  };
  try {
    const r = await API.get('/private-email/domains/' + encodeURIComponent(domainId) + '/records');
    const groups = (r && r.groups) || [];
    const html = groups.map(function (g) {
      const rows = (g.records || []).map(function (x) {
        return '<tr>'
          + '<td><strong>' + escapeHtml(x.type || '') + '</strong></td>'
          + '<td><code style="word-break:break-all">' + escapeHtml(x.name || '') + '</code></td>'
          + '<td><code style="word-break:break-all">' + escapeHtml(x.value || '') + '</code>'
          + (x.purpose ? '<div style="font-size:11px;color:var(--text-secondary)">' + escapeHtml(x.purpose) + '</div>' : '')
          + (x.note ? '<div style="font-size:11px;color:#92400e">' + escapeHtml(x.note) + '</div>' : '')
          + '</td>'
          + '<td>' + (x.priority == null ? '' : escapeHtml(String(x.priority))) + '</td>'
          + '<td>' + statusCell(x) + '</td>'
          + '<td><button class="btn btn-ghost btn-xs" data-copy="' + escapeHtml(x.value || '') + '">Copy</button></td>'
          + '</tr>';
      }).join('');
      return '<h4 style="margin:14px 0 4px">' + escapeHtml(g.title || 'Records') + '</h4>'
        + (rows
          ? '<table style="width:100%;border-collapse:collapse"><thead><tr style="text-align:left">'
            + '<th>Type</th><th>Name</th><th>Value</th><th>Priority</th><th>Status</th><th></th>'
            + '</tr></thead><tbody>' + rows + '</tbody></table>'
          : '<p style="font-size:13px;color:var(--text-secondary)">Your provider reports no records for this group.</p>');
    }).join('');
    // ── WHERE TO POST THE MAIL (David, 2026-11-20) ──────────────────────────────────────────────────
    // The DNS records only get mail as far as the provider. This URL is what turns arrived mail into
    // messages in this account, and EVERY account needs it, so it is shown on every domain rather than
    // left to a setup call. The signing key next to it is stated as a fact, not a hint: a URL with no key
    // leaves the receiver refusing deliveries, which reads as "mail is broken" when it is really
    // "the proof is missing".
    var hook = '';
    if (r && r.inbound_webhook_url) {
      hook = '<h4 style="margin:16px 0 4px">Where your mail provider posts incoming mail</h4>'
        + '<p style="font-size:12px;color:var(--text-secondary);margin:0 0 6px">'
        + 'Paste this into your mail provider as the webhook / route destination (Mailgun: Routes, '
        + 'or the domain\'s receiving settings). It is the same address for every domain.</p>'
        + '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">'
        + '<code style="word-break:break-all">' + escapeHtml(r.inbound_webhook_url) + '</code>'
        + '<button class="btn btn-ghost btn-xs" data-copy="' + escapeHtmlAttr(r.inbound_webhook_url) + '">Copy</button>'
        + '</div>'
        + (r.inbound_signing_key_configured
            ? '<p style="font-size:12px;color:#065f46;margin:8px 0 0">Signing key: <strong>set</strong> — deliveries are authenticated.</p>'
            : '<p style="font-size:12px;color:#92400e;margin:8px 0 0">Signing key: <strong>not set</strong> — your provider will reach this '
              + 'address and CoreSwift will refuse every delivery, because nothing proves it came from your provider. '
              + 'Paste the domain\'s <em>webhook signing key</em> (Mailgun: the domain\'s own settings, a 32-character '
              + 'value — not the sending API key) into the signing key field, then send yourself a test.</p>');
    }
    body.innerHTML = (html || '<p>Your mail provider returned no records for this domain.</p>')
      + hook
      + '<p style="font-size:12px;color:var(--text-secondary);margin-top:10px">Add these at your DNS host (Cloudflare: DNS &rarr; Records), then press <strong>Re-check</strong> on the domain row. Mail records stay DNS-only (grey cloud); the branded inbox CNAME is the one exception.</p>';
    Array.prototype.forEach.call(body.querySelectorAll('[data-copy]'), function (b) {
      b.onclick = function () {
        const v = b.getAttribute('data-copy') || '';
        const done = function () { b.textContent = 'Copied'; setTimeout(function () { b.textContent = 'Copy'; }, 1500); };
        if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(v).then(done, done);
        else done();
      };
    });
  } catch (e) {
    body.innerHTML = icErr('Could not read this domain\u2019s records', e.message || String(e));
  }
}

// DELETE /api/private-email/domains/:id — the OTHER route that had no caller (kanban t_2b371936).
//
// Deleting a domain also deletes the inboxes ON it (the database cascades), and a customer who
// mistypes a domain or hits the plan's domain ceiling had no way to take it back. A typed
// confirmation names that consequence; mail already received stays (the message rows keep their own
// copy and only lose the mailbox link). Since t_9d56667e the typed confirmation is the console's own
// dialog, with a labelled field, instead of a prompt() box.
function peRemoveDomain(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const name = d.domain || '';
  const boxes = (PE.boxes || []).filter(function (b) { return b.domain_id === domainId; }).length;
  showModal('Remove ' + (name || 'this domain'),
    '<p class="config-desc">' +
      (boxes ? boxes + ' inbox' + (boxes === 1 ? '' : 'es') + ' on this domain will be removed too' : 'Any inbox on this domain is removed with it') +
      ' — mail already received stays.</p>' +
    '<div class="form-group"><label for="peRemoveName">Type the domain name to confirm</label>' +
    '<input type="text" id="peRemoveName" autocomplete="off" spellcheck="false"></div>' +
    '<p class="config-desc" style="margin:0">The name to type is <strong>' + escapeHtml(name) + '</strong>.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="peRemoveDomainConfirmed(\'' + escapeHtmlAttr(String(domainId)) + '\')">Remove domain</button>');
  const el = document.getElementById('peRemoveName');
  if (el) el.focus();
}

async function peRemoveDomainConfirmed(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const name = d.domain || '';
  const el = document.getElementById('peRemoveName');
  const typed = ((el && el.value) || '').trim();
  if (typed.toLowerCase() !== name.toLowerCase()) {
    toast('Nothing was removed — the name did not match ' + (name || 'this domain') + '.', 'error');
    if (el) el.focus();
    return;
  }
  try {
    await API.del('/private-email/domains/' + encodeURIComponent(domainId));
    toast('Domain removed', 'success');
    closeModal();
    await loadInboxTab();
  } catch (e) {
    toast('Could not remove the domain: ' + (e.message || e), 'error');
  }
}

// Asks the provider again for THIS domain only (POST /api/private-email/domains/:id/verify), then
// re-reads the tab so the transport banner above moves with it: the banner is drawn from
// GET /api/comms/providers — the same store the delivery path reads — so it cannot disagree with
// where the mail will really leave from.
async function peRecheckDomain(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const btns = document.querySelectorAll('[onclick*="peRecheckDomain(\'' + domainId + '\')"]');
  Array.prototype.forEach.call(btns, function (b) { b.disabled = true; });
  try {
    const r = await API.post('/private-email/domains/' + encodeURIComponent(domainId) + '/verify');
    const st = (r && r.mailgun_state) || 'unknown';
    if (r && r.verified && r.changed) {
      toast('Mailgun reports "' + st + '" — mail from this account now leaves on ' + (d.domain || 'your domain'), 'success');
    } else if (r && r.verified) {
      toast('Mailgun reports "' + st + '" — already verified, nothing changed', 'success');
    } else {
      toast('Mailgun still reports "' + st + '" — the platform mail transport keeps carrying your mail until the domain is active', 'error');
    }
    await loadInboxTab();
  } catch (e) {
    toast('Could not re-check: ' + e.message, 'error');
    Array.prototype.forEach.call(btns, function (b) { b.disabled = false; });
  }
}

function peKeyStatusBadge(k) {
  if (k.key_status === 'usable') return '<span class="badge badge-success">readable</span>';
  if (k.key_status === 'unreadable') return '<span class="badge badge-error">re-enter key</span>';
  if (k.key_status === 'empty') return '<span class="badge badge-warning">empty</span>';
  return '<span class="badge badge-muted">—</span>';
}

function peKeysCard() {
  if (PE.keysError) return '<br>' + card('🔑 Saved provider keys', icErr('Could not read your saved keys', PE.keysError), '');
  const keys = PE.keys || [];
  const bad = keys.filter(function (k) { return k.key_status === 'unreadable'; }).length;
  const rows = keys.map(function (k) {
    return [
      escapeHtml(k.label || '—'),
      escapeHtml(k.provider || 'mailgun'),
      peKeyStatusBadge(k),
      (k.key_status === 'unreadable'
        ? '<button class="btn btn-primary btn-xs" onclick="peReenterSavedKey(\'' + k.id + '\')">Re-enter</button> '
        : '') +
      '<button class="btn btn-ghost btn-xs" onclick="peDeleteSavedKey(\'' + k.id + '\')">Delete</button>'
    ];
  });
  return '<br>' + card('🔑 Saved provider keys',
    '<p style="color:var(--text-secondary);margin:0">Named keys a domain can pick instead of pasting its own. ' +
    (bad
      ? '<strong>' + bad + ' of ' + keys.length + ' cannot be opened by the server</strong> — sends using them fail until the key is entered again.'
      : 'Every saved key can be opened by the server.') + '</p>',
    '<button class="btn btn-secondary btn-sm" onclick="peAddSavedKey()">+ Add key</button>') +
    dataTable(['Label', 'Provider', 'Status', 'Actions'], rows, 'No saved keys yet.');
}

function peReenterDomainKey(domainId) {
  const d = (PE.domains || []).filter(function (x) { return x.id === domainId; })[0] || {};
  const smtp = d.provider_type === 'smtp';
  showModal('Re-enter the ' + (smtp ? 'SMTP password' : 'Mailgun API key') + ' for ' + (d.domain || 'this domain'),
    '<p style="color:var(--text-secondary)">' + escapeHtml(d.credential_hint || 'The stored credential cannot be opened by this deployment.') + '</p>' +
    '<div class="form-group"><label>New ' + (smtp ? 'SMTP password' : 'Mailgun API key') + '</label>' +
    '<input type="password" id="peReKey" autocomplete="new-password" placeholder="paste the credential">' +
    '<span class="form-hint">Stored encrypted, never echoed back.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peReKeySave">Save and re-check</button>');
  const b = document.getElementById('peReKeySave');
  if (!b) return;
  b.addEventListener('click', async function () {
    const v = String(document.getElementById('peReKey').value || '').trim();
    if (!v) { toast('Paste the new credential', 'error'); return; }
    b.disabled = true;
    try {
      const r = await API.patch('/private-email/domains/' + encodeURIComponent(domainId),
        smtp ? { smtp_password: v } : { mailgun_api_key: v });
      closeModal();
      if (r && r.credential_status === 'usable') toast('Credential saved — the domain can send again', 'success');
      else toast('Saved, but the stored credential still cannot be opened', 'error');
      await loadInboxTab();
    } catch (e) { toast('Could not save the credential: ' + e.message, 'error'); b.disabled = false; }
  });
}

function peReenterSavedKey(keyId) {
  const k = (PE.keys || []).filter(function (x) { return x.id === keyId; })[0] || {};
  showModal('Re-enter “' + (k.label || 'saved key') + '”',
    '<p style="color:var(--text-secondary)">The stored key cannot be opened by the server. Saving here keeps the same key id, so every domain already using it starts working again — no domain has to be re-pointed.</p>' +
    '<div class="form-group"><label>New key</label><input type="password" id="peReSaved" autocomplete="new-password"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peReSavedSave">Save and re-check</button>');
  const b = document.getElementById('peReSavedSave');
  if (!b) return;
  b.addEventListener('click', async function () {
    const v = String(document.getElementById('peReSaved').value || '').trim();
    if (!v) { toast('Paste the new key', 'error'); return; }
    b.disabled = true;
    try {
      const r = await API.post('/private-email/keys', {
        label: k.label || 're-entered key',
        api_key: v,
        provider: k.provider || 'mailgun',
        replace_key_id: keyId
      });
      closeModal();
      if (r && r.key_status === 'usable') toast('Key replaced', 'success');
      else toast('Saved, but the key still cannot be opened', 'error');
      await loadInboxTab();
    } catch (e) { toast('Could not replace the key: ' + e.message, 'error'); b.disabled = false; }
  });
}

function peAddSavedKey() {
  showModal('Add a saved key',
    '<div class="form-group"><label>Label</label><input type="text" id="peNewKeyLabel" placeholder="Mailgun production" autocomplete="off"></div>' +
    '<div class="form-group"><label>Provider</label><select id="peNewKeyProvider"><option value="mailgun">Mailgun</option></select></div>' +
    '<div class="form-group"><label>API key</label><input type="password" id="peNewKeyValue" autocomplete="new-password"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peNewKeySave">Add key</button>');
  const b = document.getElementById('peNewKeySave');
  if (!b) return;
  b.addEventListener('click', async function () {
    const label = String(document.getElementById('peNewKeyLabel').value || '').trim();
    const v = String(document.getElementById('peNewKeyValue').value || '').trim();
    if (!label || !v) { toast('Label and key are required', 'error'); return; }
    b.disabled = true;
    try {
      await API.post('/private-email/keys', { label: label, api_key: v, provider: document.getElementById('peNewKeyProvider').value });
      closeModal(); toast('Key saved', 'success'); await loadInboxTab();
    } catch (e) { toast('Could not save the key: ' + e.message, 'error'); b.disabled = false; }
  });
}

function peDeleteSavedKey(keyId) {
  const k = (PE.keys || []).filter(function (x) { return x.id === keyId; })[0];
  confirmThen('Delete the saved key' + (k && k.label ? ' "' + k.label + '"' : '') + '? Domains using it lose their credential and stop sending until they are given another one.', function () {
    API.del('/private-email/keys/' + encodeURIComponent(keyId))
      .then(function () { toast('Key deleted', 'success'); loadInboxTab(); })
      .catch(function (e) { toast('Could not delete: ' + e.message, 'error'); });
  });
}

async function peSend() {
  const btn = document.getElementById('peSendBtn');
  const from = document.getElementById('peFrom').value.trim();
  const to = document.getElementById('peTo').value.trim();
  const subject = document.getElementById('peSubject').value.trim();
  const body = document.getElementById('peBody').value.trim();
  if (!from || !to || !subject || !body) { toast('From, To, Subject and Body are required', 'error'); return; }
  if (btn) btn.disabled = true;
  try {
    await API.post('/private-email/send', { from_address: from, to: to, subject: subject, body: body });
    toast('Email sent', 'success');
    document.getElementById('peBody').value = '';
  } catch (e) { toast('Send failed: ' + e.message, 'error'); }
  finally { if (btn) btn.disabled = false; }
}

// ── Add a domain: the credential step (kanban t_ff03e048) ───────────────────
// This modal used to collect Domain / Label / Provider and post exactly those, so
// EVERY "Add domain" was a 400 from a handler that requires a credential:
//   mailgun -> "Either mailgun_api_key or api_key_id is required"
//   smtp    -> "smtp_host is required for SMTP provider"
// Add-domain is the front door of the whole Private Email feature (domains ->
// mailboxes -> send/inbound), so the feature could not be entered at all.
// SENDING and RECEIVING are two separate choices (kanban t_04db9228 / t_422cf04d), and the
// provider list reflects only what the send path really does: Mailgun, or SMTP — which is how this
// deployment carries Amazon SES, SendGrid, Postmark, Google Workspace and a customer's own server.
// WHAT RECEIVES is its own select below it (Mailgun, SendGrid Inbound Parse, or nowhere); it is a
// separate column (inbound_provider), so choosing SMTP sending never takes inbound mail away and
// choosing SendGrid receiving never moves the customer's outbound mail. Do not merge the two lists
// back into one "provider": that is the shape that used to make a SendGrid choice create a Mailgun
// domain, and the shape that left an SMTP domain unable to receive at all.
// Mailgun sending needs the key of the account that ALREADY carries the domain
// (validate_mailgun_domain does GET /v3/domains/<domain> with that key), so a platform-wide key is
// not an option for a customer's own domain; when Mailgun RECEIVES only, the same key is used to
// show and re-check the domain's records — the copy under the field says which of the two it is.

// ── HOW THIS ACCOUNT SENDS (kanban B208, 2026-11-21) ─────────────────────────────────────────────
// The send path has carried three transports for a while — Mailgun's API, SMTP.com's HTTP API, and a
// generic SMTP relay — but nothing in the product could CHOOSE one, so an account was tied to Mailgun
// by the absence of a control rather than on purpose. This is that control: point a verified domain at
// your own server (Amazon SES, Postmark, Google Workspace, your host) and every automation, campaign
// and receipt for that domain leaves through it instead.
async function peRenderRelay() {
  const el = document.getElementById('peRelay');
  if (!el) return;
  let domains = [];
  try { const d = await API.get('/private-email/domains'); domains = Array.isArray(d) ? d : ((d && (d.items || d.domains)) || []); } catch (e) { el.innerHTML = ''; return; }
  if (!domains.length) { el.innerHTML = ''; return; }
  const rows = domains.map(function (d) {
    const name = d.domain || d.name || '';
    const how = d.provider_type || d.sending_provider || 'mailgun';
    const label = how === 'smtp_relay' ? '<span class="badge badge-success">your own mail server</span>'
      : how === 'smtp' ? '<span class="badge badge-muted">SMTP.com (vendor)</span>'
      : '<span class="badge badge-muted">Mailgun</span>';
    return '<div style="display:flex;gap:10px;align-items:center;padding:8px 0;border-top:1px solid var(--border,#2a2a2a)">' +
      '<strong style="flex:1;overflow:hidden;text-overflow:ellipsis">' + escapeHtml(name) + '</strong>' + label +
      '<button type="button" class="btn btn-ghost btn-xs" data-perelay="' + escapeHtmlAttr(String(d.id)) + '" data-pedomain="' + escapeHtmlAttr(name) + '">Change</button>' +
      '</div>';
  }).join('');
  el.innerHTML = card('How this account sends',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Mail can leave through Mailgun or through <strong>your own mail server</strong> — Amazon SES, Postmark, Google Workspace, or any SMTP host you already pay for. Switching moves nothing else: your inboxes, history and records stay exactly where they are.</p>' +
    rows +
    '<p style="color:var(--text-secondary);font-size:12px;margin:12px 0 0">A domain on your own server needs the DNS records your new provider gives you; the records table above belongs to Mailgun.</p>');
}

function peRelayModal(domainId, domainName) {
  const cur = (PE.domains || []).find(function (d) { return String(d.id) === String(domainId); }) || {};
  const how = cur.provider_type || cur.sending_provider || 'mailgun';
  showModal('How ' + domainName + ' sends',
    '<div class="form-group"><label>Transport</label><select id="peRelayKind" onchange="peRelayFields()">' +
      '<option value="mailgun"' + (how === 'mailgun' ? ' selected' : '') + '>Mailgun (its API)</option>' +
      '<option value="smtp_relay"' + (how === 'smtp_relay' ? ' selected' : '') + '>My own mail server (SMTP)</option>' +
    '</select></div>' +
    '<div id="peRelayBody">' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0 0 10px">Your server needs a host, a username and a password. If the username is an email address, the From uses that address.</p>' +
    '<div class="form-group"><label>Host</label><input type="text" id="peRelayHost" placeholder="smtp.postmarkapp.com"></div>' +
    '<div class="form-group"><label>Port</label><input type="number" id="peRelayPort" placeholder="587" min="1" max="65535"></div>' +
    '<div class="form-group"><label>Username</label><input type="text" id="peRelayUser" placeholder="often your sending address"></div>' +
    '<div class="form-group"><label>Password</label><input type="password" id="peRelayPass" placeholder="leave blank to keep the stored one"></div>' +
    '<label style="display:flex;gap:8px;align-items:center;font-size:13px"><input type="checkbox" id="peRelayTls" checked> Use TLS (STARTTLS)</label>' +
    '</div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peRelaySave">Save</button>');
  peRelayFields();
  const save = document.getElementById('peRelaySave');
  if (save) save.onclick = function () { peRelaySave(domainId); };
}

function peRelayFields() {
  const k = document.getElementById('peRelayKind');
  const body = document.getElementById('peRelayBody');
  if (k && body) body.style.display = (k.value === 'smtp_relay') ? '' : 'none';
}

async function peRelaySave(domainId) {
  const kind = document.getElementById('peRelayKind').value;
  const payload = { sending_provider: kind };
  if (kind === 'smtp_relay') {
    const host = (document.getElementById('peRelayHost').value || '').trim();
    const port = (document.getElementById('peRelayPort').value || '').trim();
    const user = (document.getElementById('peRelayUser').value || '').trim();
    const pass = (document.getElementById('peRelayPass').value || '').trim();
    if (!host) { toast('Your server needs a host — for example smtp.postmarkapp.com', 'error'); return; }
    payload.smtp_host = host;
    if (port) payload.smtp_port = parseInt(port, 10);
    if (user) payload.smtp_username = user;
    if (pass) payload.smtp_password = pass;
    payload.smtp_tls = document.getElementById('peRelayTls').checked;
  }
  try {
    await API.patch('/private-email/domains/' + encodeURIComponent(domainId), payload);
    closeModal();
    toast(kind === 'smtp_relay' ? 'This domain now sends through your own mail server' : 'This domain sends through Mailgun again', 'success');
    peRenderRelay();
  } catch (e) { toast('Could not change it: ' + (e.message || e), 'error'); }
}

document.addEventListener('click', function (ev) {
  const t = ev.target; if (!t || !t.closest) return;
  const b = t.closest('[data-perelay]');
  if (b) { ev.preventDefault(); peRelayModal(b.getAttribute('data-perelay'), b.getAttribute('data-pedomain') || 'this domain'); }
});

function peProviderFields() {
  const p = document.getElementById('peNewProvider');
  if (!p) return;
  // Sending and receiving are asked separately, but the DEFAULT must stay exactly what this
  // modal did before this choice existed: a Mailgun domain receives with Mailgun, an SMTP one only
  // sends. A choice the operator made by hand is never overwritten.
  const rv = document.getElementById('peNewReceiving');
  if (rv && !window._peRecvTouched) rv.value = (p.value === 'smtp' ? 'none' : 'mailgun');
  peReceivingFields();
  const t = document.getElementById('peDomainSave');
  if (t) t.disabled = false;
}

// Which fields belong to the RECEIVING answer, and the sentence that says what it means.
function peReceivingTouched() { window._peRecvTouched = true; peReceivingFields(); }
function peReceivingFields() {
  const r = document.getElementById('peNewReceiving');
  if (!r) return;
  const pv = document.getElementById('peNewProvider');
  const send = pv ? pv.value : 'mailgun';
  const v = r.value;
  // ONE place decides which blocks are open, because a Mailgun credential is needed by EITHER
  // answer that names Mailgun: sending through it, or receiving through it. The server refuses
  // sending=smtp + receiving=mailgun without that key ("its records can be shown and checked"), so
  // the key fields must be reachable from this modal instead of hidden behind the Sending answer.
  const needsMailgun = (send === 'mailgun') || (v === 'mailgun');
  const mg = document.getElementById('peMailgunFields');
  if (mg) mg.style.display = needsMailgun ? '' : 'none';
  const sm = document.getElementById('peSmtpFields');
  if (sm) sm.style.display = (send === 'smtp' ? '' : 'none');
  const kf = document.getElementById('peRecvKeyFields');
  if (kf) kf.style.display = (v === 'mailgun' ? '' : 'none');
  const sg = document.getElementById('peRecvSgFields');
  if (sg) sg.style.display = (v === 'sendgrid' ? '' : 'none');
  // The Mailgun API key means two different things, so the sentence under it must not promise the
  // wrong one (kanban t_422cf04d): when Mailgun SENDS, the key is verified against Mailgun before
  // the domain is saved; when Mailgun only RECEIVES, the same key is what makes this domain's
  // records readable, and the SMTP credentials above are what actually send. Until this was split,
  // the receiving-only combination told the customer their domain would be "verified against that
  // account before it is saved", which the SMTP create path never does.
  const kh = document.getElementById('peMailgunKeyHint');
  if (kh) kh.innerHTML = (send === 'mailgun')
    ? 'Required. Use the key of the Mailgun account that already carries this domain: the domain is verified against that account before it is saved, so a shared platform key cannot add your domain. Stored encrypted with the domain, never echoed back.'
    : 'Required because Mailgun is the RECEIVER here: CoreSwift uses this key to show and re-check this domain&rsquo;s mail records. Your sending stays on the server above, so this key never sends your mail. Stored encrypted with the domain, never echoed back.';
  const hint = document.getElementById('peNewReceivingHint');
  if (hint) hint.innerHTML = v === 'sendgrid'
    ? 'SendGrid receives this domain through its Inbound Parse webhook. No key to paste here: the address for SendGrid is issued on the domain row after saving.'
    : (v === 'none'
      ? 'This domain only sends. Mail addressed to it is not accepted by this installation.'
      : 'Mailgun receives this domain. Paste this domain&rsquo;s webhook signing key below; without it Mailgun deliveries for this domain are refused (401, nothing created). You can also set or rotate it later from the domain row.');
}

function peOpenAddDomain() {
  // A fresh modal starts with no hand-made choice, so the defaults follow the sending provider.
  window._peRecvTouched = false;
  const savedKeys = (PE.keys || []).filter(function (k) { return (k.provider || 'mailgun') === 'mailgun'; });
  const keyOpts = savedKeys.map(function (k) {
    return '<option value="' + escapeHtmlAttr(k.id) + '">' + escapeHtml(k.label || 'saved key') +
      (k.key_status === 'unreadable' ? ' — cannot be opened by the server' : '') + '</option>';
  }).join('');
  showModal('Add a domain',
    '<div class="form-group"><label>Domain</label>' +
    '<input type="text" id="peNewDomain" placeholder="mail.yourdomain.com" autocomplete="off">' +
    '<span class="form-hint">The sending domain, spelled exactly as the provider knows it.</span></div>' +
    '<div class="form-group"><label>Label (optional)</label><input type="text" id="peNewLabel" autocomplete="off"></div>' +
    '<div class="form-group"><label>Provider</label>' +
    '<select id="peNewProvider" onchange="peProviderFields()">' +
    '<option value="mailgun">Mailgun</option>' +
    '<option value="smtp">SMTP (a mail server you run)</option>' +
    '</select>' +
    '<span class="form-hint">Sending = Mailgun, or ANY SMTP service: Amazon SES, SendGrid, Postmark, Google Workspace, or a mail server you run. Receiving is a separate choice, right below &mdash; so you can, for example, send through Amazon SES and still receive through Mailgun.</span></div>' +
    '<div class="form-group"><label>How this domain receives mail</label>' +
    '<select id="peNewReceiving" onchange="peReceivingTouched()">' +
    '<option value="mailgun">Mailgun</option>' +
    '<option value="sendgrid">SendGrid (Inbound Parse)</option>' +
    '<option value="none">Nowhere — this domain only sends</option>' +
    '</select>' +
    '<span class="form-hint" id="peNewReceivingHint"></span></div>' +
    '<div id="peRecvKeyFields">' +
    '<div class="form-group"><label>Inbound webhook signing key (optional)</label>' +
    '<input type="password" id="peNewWebhook" autocomplete="new-password">' +
    '<span class="form-hint">Only needed to RECEIVE mail on this domain. It is this domain&rsquo;s own <b>webhook signing key</b> from Mailgun &mdash; Send &rarr; Domains &rarr; your domain &rarr; Webhook signing key. Mailgun signs every inbound delivery with it and CoreSwift verifies that signature before a delivery becomes a contact or a ticket; <b>without it, inbound mail for this domain is refused</b> (401, nothing created). Leave empty for a domain you only send from &mdash; you can set or rotate it later from the domain row. Stored encrypted, never echoed back.</span></div>' +
    '</div>' +
    '<div id="peRecvSgFields" style="display:none">' +
    '<span class="form-hint">SendGrid receives this domain through its <b>Inbound Parse</b> webhook. There is nothing to paste here: the address to paste into SendGrid is issued on this domain&rsquo;s own row after it is saved &mdash; open <b>DNS records</b> on the row to copy it.</span></div>' +
    '<div id="peMailgunFields">' +
    '<div class="form-group"><label>Mailgun API key</label>' +
    '<input type="password" id="peNewKey" autocomplete="new-password" placeholder="key-...">' +
    '<span class="form-hint" id="peMailgunKeyHint">Required. Use the key of the Mailgun account that already carries this domain: the domain is verified against that account before it is saved, so a shared platform key cannot add your domain. Stored encrypted with the domain, never echoed back.</span></div>' +
    (keyOpts
      ? '<div class="form-group"><label>or use a saved key</label>' +
        '<select id="peNewSavedKey"><option value="">(paste a new key above)</option>' + keyOpts + '</select>' +
        '<span class="form-hint">Saved keys are the ones listed in "Saved provider keys" below; a domain can point at one instead of carrying its own copy.</span></div>'
      : '') +
    '<div class="form-group"><label>Region</label>' +
    '<select id="peNewRegion"><option value="us">US (api.mailgun.net)</option><option value="eu">EU (api.eu.mailgun.net)</option></select></div>' +
    '</div>' +
    '<div id="peSmtpFields" style="display:none">' +
    '<p style="color:var(--text-secondary);margin:0">Nothing is sent to the mail server before the domain is saved, so a wrong host or password is only reported by the first send.</p>' +
    '<div class="form-group"><label>SMTP host</label>' +
    '<input type="text" id="peNewSmtpHost" placeholder="smtp.yourdomain.com" autocomplete="off"></div>' +
    '<div class="form-group"><label>Port</label><input type="number" id="peNewSmtpPort" value="587"></div>' +
    '<div class="form-group"><label>Username</label><input type="text" id="peNewSmtpUser" autocomplete="off"></div>' +
    '<div class="form-group"><label>Password</label><input type="password" id="peNewSmtpPass" autocomplete="new-password"></div>' +
    '<div class="form-group"><label><input type="checkbox" id="peNewSmtpTls" checked> Use STARTTLS</label></div>' +
    '</div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peDomainSave">Add domain</button>');
  peProviderFields();
  const b = document.getElementById('peDomainSave');
  if (b) b.addEventListener('click', async () => {
    const domain = document.getElementById('peNewDomain').value.trim();
    if (!domain) { toast('Enter the domain', 'error'); return; }
    const provider = document.getElementById('peNewProvider').value;
    const label = document.getElementById('peNewLabel').value.trim();
    const payload = { domain: domain, provider_type: provider };
    // Both answers travel explicitly (defaults preserved by peProviderFields): a domain added
    // here is never silently left on the sending provider's receiving default.
    const recvEl = document.getElementById('peNewReceiving');
    const recv = recvEl ? recvEl.value : '';
    payload.sending_provider = provider;
    if (recv) payload.receiving_provider = recv;
    if (label) payload.label = label;
    if (provider === 'smtp') {
      const host = document.getElementById('peNewSmtpHost').value.trim();
      const user = document.getElementById('peNewSmtpUser').value.trim();
      const pass = document.getElementById('peNewSmtpPass').value;
      if (!host || !user || !pass) { toast('SMTP needs a host, a username and a password', 'error'); return; }
      payload.smtp_host = host;
      payload.smtp_port = parseInt(document.getElementById('peNewSmtpPort').value, 10) || 587;
      payload.smtp_username = user;
      payload.smtp_password = pass;
      payload.smtp_tls = !!document.getElementById('peNewSmtpTls').checked;
    }
    // A Mailgun credential belongs to EITHER answer that names Mailgun (send through it, or
    // receive through it), so it is collected whenever one of the two does.
    const needsMailgun = (provider === 'mailgun') || (recv === 'mailgun');
    if (needsMailgun) {
      const savedEl = document.getElementById('peNewSavedKey');
      const chosen = savedEl ? savedEl.value : '';
      const key = document.getElementById('peNewKey').value.trim();
      payload.mailgun_region = document.getElementById('peNewRegion').value;
      // A saved key wins when one is picked; otherwise the pasted key is required.
      // Failing here beats a 400 after submit, which is what this modal always did.
      if (chosen) payload.api_key_id = chosen;
      else if (key) payload.mailgun_api_key = key;
      else { toast('Paste the Mailgun API key for this domain, or pick a saved key', 'error'); return; }
    }
    // The signing key belongs to the RECEIVING answer, so it is sent for an SMTP-sending domain
    // too (that combination is the whole point of asking the two questions separately). Only sent
    // when something was typed, so an empty box can never clear a key on an add.
    const whEl = document.getElementById('peNewWebhook');
    const wh = whEl ? whEl.value.trim() : '';
    if (wh) payload.webhook_signing_key = wh;
    b.disabled = true;
    try {
      await API.post('/private-email/domains', payload);
      closeModal(); toast('Domain added', 'success'); await loadInboxTab();
      // The same nudge the row's own Receiving select gives: a SendGrid domain is not armed at
      // SendGrid until the address ON THE ROW is pasted into their Inbound Parse settings.
      if (recv === 'sendgrid') {
        toast('Open DNS records on the new domain for the Inbound Parse address to paste into SendGrid.', 'info');
      }
    } catch (e) {
      // A plan gate is a real answer, not a bug — show it where the user is standing.
      toast('Could not add the domain: ' + e.message, 'error');
      b.disabled = false;
    }
  });
}

function peOpenAutoReply() {
  const opts = PE.domains.map(d => '<option value="' + escapeHtmlAttr(d.id) + '">' + escapeHtml(d.domain || '') + '</option>').join('');
  showModal('New auto-reply',
    (opts ? '' : '<p style="color:var(--text-secondary)">An auto-reply belongs to a domain, and this account has none yet.</p>') +
    '<div class="form-group"><label>Domain</label><select id="peArDomain">' + (opts || '<option value="">no domains</option>') + '</select></div>' +
    '<div class="form-group"><label>Name</label><input type="text" id="peArName" autocomplete="off"></div>' +
    '<div class="form-group"><label>Trigger</label>' +
    '<select id="peArTrigger"><option value="all">every message</option><option value="keyword">Keyword</option><option value="sender">Sender</option></select></div>' +
    '<div class="form-group"><label>Trigger value (for keyword/sender)</label><input type="text" id="peArValue" autocomplete="off"></div>' +
    '<div class="form-group"><label>Subject</label><input type="text" id="peArSubject" autocomplete="off"></div>' +
    '<div class="form-group"><label>Body (HTML)</label><input type="text" id="peArBody" autocomplete="off"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peArSave"' + (opts ? '' : ' disabled') + '>Create auto-reply</button>');
  const b = document.getElementById('peArSave');
  if (b) b.addEventListener('click', async () => {
    const domainId = document.getElementById('peArDomain').value;
    const name = document.getElementById('peArName').value.trim();
    const body = document.getElementById('peArBody').value.trim();
    if (!domainId || !name || !body) { toast('Domain, Name and Body are required', 'error'); return; }
    b.disabled = true;
    const payload = {
      domain_id: domainId, name: name,
      trigger_type: document.getElementById('peArTrigger').value,
      body_html: body
    };
    const val = document.getElementById('peArValue').value.trim();
    if (val) payload.trigger_value = val;
    const subj = document.getElementById('peArSubject').value.trim();
    if (subj) payload.subject = subj;
    try {
      await API.post('/private-email/auto-replies', payload);
      closeModal(); toast('Auto-reply created', 'success'); await loadInboxTab();
    } catch (e) { toast('Could not create: ' + e.message, 'error'); b.disabled = false; }
  });
}

function peOpenSupportBox() {
  const opts = PE.boxes.filter(b => b.status === 'active')
    .map(b => '<option value="' + escapeHtmlAttr(b.id) + '"' + (PE.support && PE.support.box_id === b.id ? ' selected' : '') + '>' + escapeHtml(b.email_address) + '</option>').join('');
  showModal('Support box',
    (opts ? '<p style="color:var(--text-secondary);margin-bottom:14px">Mail forwarded to the chosen mailbox opens a support ticket automatically.</p>'
          : '<p style="color:var(--text-secondary)">This account has no active mailbox yet, so there is nothing to forward to.</p>') +
    '<div class="form-group"><label>Mailbox</label><select id="peSbBox">' + (opts || '<option value="">no mailboxes</option>') + '</select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peSbSave"' + (opts ? '' : ' disabled') + '>Save</button>');
  const b = document.getElementById('peSbSave');
  if (b) b.addEventListener('click', async () => {
    const boxId = document.getElementById('peSbBox').value;
    if (!boxId) { toast('Pick a mailbox', 'error'); return; }
    b.disabled = true;
    try {
      await API.put('/private-email/support-box', { box_id: boxId });
      closeModal(); toast('Support box saved', 'success'); await loadInboxTab();
    } catch (e) { toast('Could not save: ' + e.message, 'error'); b.disabled = false; }
  });
}
TAB_RENDERERS['inbox'] = inboxShell;

TAB_RENDERERS['email-settings'] = inboxShell;
TAB_LOADERS['inbox'] = loadInboxTab;
TAB_LOADERS['email-settings'] = loadInboxTab;

// ── New inbox: pick a verified domain, ask the SERVER whether it may carry an inbox, then create ──
// The gate is the server's own answer (GET /private-email/domains/:id/records -> `can_create_mailbox`
// = verified AND its sending records present), never a local guess: a customer can never make an
// address that cannot receive, and the sentence beside the button cannot disagree with the write.
const PE_NEWBOX = { domId: null, ok: false, checked: false, err: null };

// ── HOW THIS ADDRESS RECEIVES (kanban t_19c299dd) ───────────────────────────────────────────
// Inbound used to be WEBHOOK-ONLY, so a mailbox on an ordinary SMTP server could send from here
// and never receive into it: the mail stayed in the customer's own mailbox and this inbox stayed
// empty. The owner now points CoreSwift at their OWN IMAP mailbox. Two facts the screen states in
// plain words: the password is stored sealed and never comes back (the answer says only that one
// is saved), and only a password / app password works — no OAuth for Gmail or Microsoft yet.
function peOpenInbound(boxId) {
  const box = (PE.boxes || []).find(function (b) { return b.id === boxId; }) || {};
  const isImap = box.inbound_mode === 'imap';
  const lastPolled = box.imap_last_polled_at ? new Date(box.imap_last_polled_at).toLocaleString() : 'never';
  const field = function (id, label, value, type, hint) {
    return '<div class="form-group"><label for="' + id + '">' + label + '</label>' +
      '<input type="' + (type || 'text') + '" id="' + id + '" value="' + escapeHtmlAttr(value || '') + '" autocomplete="off">' +
      (hint ? '<span class="form-hint">' + hint + '</span>' : '') + '</div>';
  };
  showModal('How this address receives',
    '<p style="color:var(--text-secondary);margin-top:0">Mail to <code>' + escapeHtml(box.email_address || '') + '</code> can arrive two ways. ' +
      '<b>Provider webhook</b> is the normal one: your mail provider posts each message to us. ' +
      '<b>My own IMAP mailbox</b> is for an address that lives on a normal mail server with no webhook — we log in and read it for you, ' +
      'within about a minute of arrival.</p>' +
    '<div class="form-group"><label for="peImapMode">Receiving mode</label>' +
      '<select id="peImapMode">' +
        '<option value="webhook"' + (isImap ? '' : ' selected') + '>Provider webhook (normal)</option>' +
        '<option value="imap"' + (isImap ? ' selected' : '') + '>My own IMAP mailbox</option>' +
      '</select></div>' +
    '<div id="peImapFields">' +
      field('peImapHost', 'Mail server', box.imap_host, 'text', 'For example imap.privateemail.com or imap.gmail.com.') +
      '<div class="form-group"><label for="peImapPort">Port</label>' +
        '<input type="number" id="peImapPort" value="' + escapeHtmlAttr(String(box.imap_port || (box.imap_tls === false ? 143 : 993))) + '" autocomplete="off">' +
        '<span class="form-hint">993 for a secure connection (the usual), 143 otherwise.</span></div>' +
      '<div class="form-group"><label style="display:flex;gap:8px;align-items:center">' +
        '<input type="checkbox" id="peImapTls"' + (box.imap_tls === false ? '' : ' checked') + '>' +
        '<span>Use a secure (TLS) connection</span></label></div>' +
      field('peImapUser', 'Username', box.imap_username, 'text', 'Usually the full email address.') +
      field('peImapPass', 'Password', '', 'password',
        (box.imap_secret_configured ? 'A password is already saved — leave this blank to keep it. ' : '') +
        'An app password is required where the provider offers one (Gmail, Yahoo, Outlook). ' +
        'Only a password or app password works here — signing in with Google or Microsoft is not supported yet.') +
    '</div>' +
    '<p id="peImapAnswer" style="margin:12px 0 0;color:var(--text-secondary)"></p>' +
    '<p style="color:var(--text-secondary);margin:12px 0 0">Last checked: <b>' + escapeHtml(lastPolled) + '</b>. ' +
      (box.imap_last_error
        ? '<br><span style="color:var(--danger,#dc2626)">Last problem: ' + escapeHtml(box.imap_last_error) + '</span>'
        : '<br>No problem reported.') + '</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-ghost" id="peImapTest">Test connection</button>' +
    '<button class="btn btn-primary" id="peImapSave">Save</button>');

  const modeEl = document.getElementById('peImapMode');
  const fieldsEl = document.getElementById('peImapFields');
  const answerEl = document.getElementById('peImapAnswer');
  const paint = function () {
    if (!fieldsEl) return;
    fieldsEl.style.display = modeEl && modeEl.value === 'imap' ? '' : 'none';
  };
  if (modeEl) modeEl.addEventListener('change', paint);
  paint();

  const payload = function () {
    const num = Number((document.getElementById('peImapPort') || {}).value || 0);
    const tls = !!(document.getElementById('peImapTls') || {}).checked;
    const body = {
      mode: (modeEl || {}).value || 'imap',
      host: String((document.getElementById('peImapHost') || {}).value || '').trim(),
      port: num > 0 ? num : null,
      tls: tls,
      username: String((document.getElementById('peImapUser') || {}).value || '').trim(),
      password: String((document.getElementById('peImapPass') || {}).value || '')
    };
    if (!body.password) delete body.password;
    return body;
  };

  const testBtn = document.getElementById('peImapTest');
  if (testBtn) testBtn.addEventListener('click', async function () {
    const body = payload();
    if (!body.host || !body.username) { toast('Enter the server and the username first', 'error'); return; }
    testBtn.disabled = true;
    if (answerEl) { answerEl.textContent = 'Asking the mail server…'; answerEl.style.color = 'var(--text-secondary)'; }
    try {
      const r = await API.post('/private-email/boxes/' + encodeURIComponent(boxId) + '/imap/test', body);
      if (answerEl) {
        answerEl.textContent = r.answer || (r.ok ? 'The mail server answered.' : 'The mail server refused.');
        answerEl.style.color = r.ok ? 'var(--success,#16a34a)' : 'var(--danger,#dc2626)';
      }
    } catch (e) {
      if (answerEl) { answerEl.textContent = 'Could not test: ' + e.message; answerEl.style.color = 'var(--danger,#dc2626)'; }
    }
    testBtn.disabled = false;
  });

  const saveBtn = document.getElementById('peImapSave');
  if (saveBtn) saveBtn.addEventListener('click', async function () {
    const body = payload();
    saveBtn.disabled = true;
    try {
      const r = await API.put('/private-email/boxes/' + encodeURIComponent(boxId) + '/imap', body);
      closeModal();
      toast(r.answer || 'Saved', 'success');
      await loadInboxTab();
    } catch (e) {
      toast('Could not save: ' + e.message, 'error');
      saveBtn.disabled = false;
    }
  });
}

function peOpenNewBox() {
  const verified = (PE.domains || []).filter(function (d) { return !!d.verified; });
  if (!verified.length) { toast('Verify a domain first — press Re-check on the domain row', 'error'); return; }
  PE_NEWBOX.domId = null; PE_NEWBOX.ok = false; PE_NEWBOX.checked = false; PE_NEWBOX.err = null;
  const opts = verified.map(function (d) {
    return '<option value="' + escapeHtmlAttr(d.id) + '">' + escapeHtml(d.domain || '') + '</option>';
  }).join('');
  showModal('New inbox',
    '<div class="form-group"><label>Domain</label>' +
      '<select id="peNewBoxDomain" onchange="peNewBoxCheck(this.value)">' + opts + '</select>' +
      '<span class="form-hint">Only verified domains are listed — an inbox can only receive on a domain whose DNS records pass.</span></div>' +
    '<div class="form-group"><label>Address</label>' +
      '<input type="text" id="peNewBoxLocal" placeholder="info" autocomplete="off" oninput="peNewBoxPaint()">' +
      '<span class="form-hint">The part before the @. <span id="peNewBoxPreview"></span></span></div>' +
    // THE TICKET SWITCH, on the create form where David asked for it. Ticked by default: an inbox is
    // normally the support kind. Untick for an affiliates/receipts address where a ticket makes no sense.
    '<div class="form-group"><label style="display:flex;gap:8px;align-items:flex-start">' +
      '<input type="checkbox" id="pmCreatesTicket" checked style="margin-top:3px">' +
      '<span><strong>Mail here opens a support ticket</strong>' +
      '<br><span class="form-hint">Untick for an inbox nobody needs tickets from — an affiliates list, ' +
      'a receipts address, a no-reply. Mail still arrives and still creates the contact.</span></span></label></div>' +
    '<p id="peNewBoxState" style="color:var(--text-secondary);margin:0">Checking whether this domain can take an inbox…</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peNewBoxCreate" disabled>Create inbox</button>');
  peNewBoxCheck(verified[0].id);
  const b = document.getElementById('peNewBoxCreate');
  if (!b) return;
  b.addEventListener('click', async function () {
    const dom = (document.getElementById('peNewBoxDomain') || {}).value || '';
    const local = String((document.getElementById('peNewBoxLocal') || {}).value || '').trim().toLowerCase();
    if (!local) { toast('Enter the part before the @', 'error'); return; }
    b.disabled = true; b.textContent = 'Creating…';
    try {
      // THE TICKET SWITCH (David, 2026-11-27): the column existed and the inbound webhook honoured it, but
      // nothing set it on creation, so every console-made inbox silently produced NO tickets. Ticked by
      // default because an inbox is normally the support kind; untick it for an affiliates or receipts
      // inbox that should never open a ticket.
      const ct = document.getElementById('pmCreatesTicket');
      await API.post('/private-email/boxes', { domain_id: dom, local_part: local,
        creates_ticket: !!(ct && ct.checked) });
      closeModal(); toast('Inbox created — open it from its row', 'success'); await loadInboxTab();
    } catch (e) {
      b.disabled = false; b.textContent = 'Create inbox';
      toast('Could not create the inbox: ' + ((e && e.message) || e), 'error');
    }
  });
}

async function peNewBoxCheck(domId) {
  PE_NEWBOX.domId = domId; PE_NEWBOX.ok = false; PE_NEWBOX.checked = false; PE_NEWBOX.err = null;
  peNewBoxPaint();
  let rec = null;
  try { rec = await API.get('/private-email/domains/' + encodeURIComponent(domId) + '/records'); }
  catch (e) {
    if (PE_NEWBOX.domId === domId) { PE_NEWBOX.checked = true; PE_NEWBOX.err = ((e && e.message) || String(e)); peNewBoxPaint(); }
    return;
  }
  // A slow answer for a domain the customer has already switched away from must not overwrite the
  // state of the domain they are looking at now.
  if (PE_NEWBOX.domId !== domId) return;
  PE_NEWBOX.checked = true;
  PE_NEWBOX.ok = !!(rec && rec.can_create_mailbox);
  peNewBoxPaint();
}

function peNewBoxPaint() {
  const domEl = document.getElementById('peNewBoxDomain');
  if (!domEl) return;                       // the modal was closed while the check was in flight
  const localEl = document.getElementById('peNewBoxLocal');
  const stateEl = document.getElementById('peNewBoxState');
  const prevEl = document.getElementById('peNewBoxPreview');
  const b = document.getElementById('peNewBoxCreate');
  const local = String((localEl && localEl.value) || '').trim().toLowerCase();
  const dom = (PE.domains || []).filter(function (d) { return d.id === PE_NEWBOX.domId; })[0] || {};
  if (prevEl) prevEl.innerHTML = local ? '<code>' + escapeHtml(local + '@' + (dom.domain || '')) + '</code>' : '';
  if (b) b.disabled = !(local && PE_NEWBOX.ok);
  if (!stateEl) return;
  if (!local) { stateEl.textContent = 'Enter the part before the @ — for example info.'; return; }
  if (!PE_NEWBOX.checked) { stateEl.textContent = 'Checking whether this domain can take an inbox…'; return; }
  if (PE_NEWBOX.err) {
    stateEl.innerHTML = 'Could not check this domain: ' + escapeHtml(PE_NEWBOX.err) +
      '. You can still try — the server refuses an inbox on a domain that cannot receive.';
    if (b) b.disabled = false;               // the server is the last word; let the attempt answer
    return;
  }
  if (PE_NEWBOX.ok) {
    stateEl.innerHTML = 'This domain is verified — <b>' + escapeHtml(local + '@' + (dom.domain || '')) +
      '</b> can receive mail as soon as it is created.';
  } else {
    stateEl.innerHTML = 'This domain is not ready yet: add the DNS records it lists and press <b>Re-check</b> on its row. ' +
      'An inbox made on an unverified domain could not receive mail.';
  }
}

// ── Private email: per-id mailbox + auto-reply actions ──────────────────────
// Inbox -> Mailboxes -> Edit — the ONE place an address's signature is CHOSEN (kanban t_030e1845,
// approved by David). Library -> Signatures stays the ONE place a signature is WRITTEN (text, P.S.,
// P.P.S., logo). The dropdown has the four approved choices:
//   Workspace default    the workspace's default Library signature (what every address did before)
//   Choose from Library  any row of Library -> Signatures, with a server-rendered live preview
//   Write one for this address  Name/Title/Company/Phone/Line + P.S. + P.P.S. + preview
//   No signature         nothing is printed at all
// Every preview comes from POST /private-email/signature/preview — the same renderer the send path
// runs — so the pane can never describe a block the mailer would not emit. The legacy free-text
// `signature` column is NOT touched here and still prints where it did before.
function peEditBox(id) {
  const b = PE.boxes.filter(function (x) { return x.id === id; })[0];
  if (!b) { toast('Mailbox not found — reload the tab', 'error'); return; }
  const mode0 = ['inherit', 'library', 'custom', 'off'].indexOf(b.signature_mode) >= 0 ? b.signature_mode : 'inherit';

  function fld(id, label, val, ph) {
    return '<div class="form-group"><label for="' + id + '">' + label + '</label>' +
      '<input type="text" id="' + id + '" value="' + escapeHtmlAttr(val || '') + '" placeholder="' + escapeHtmlAttr(ph || '') + '" autocomplete="off"></div>';
  }

  showModal('Mailbox ' + (b.email_address || ''),
    '<div class="form-group"><label for="peBoxSigMode">Signature for this address</label>' +
      '<select id="peBoxSigMode">' +
        '<option value="inherit">Workspace default</option>' +
        '<option value="library">Choose from Library</option>' +
        '<option value="custom">Write one for this address</option>' +
        '<option value="off">No signature</option>' +
      '</select>' +
      '<span class="form-hint">Signatures themselves are written once in Library &rarr; Signatures (text, P.S., P.P.S., logo).</span></div>' +
    '<div class="form-group" id="peBoxSigLibWrap" style="display:none">' +
      '<label for="peBoxSigLib">Library signature</label><select id="peBoxSigLib"></select></div>' +
    '<div id="peBoxSigOwnWrap" style="display:none">' +
      fld('peBoxSigName', 'Name', b.signature_full_name, 'who the mail is from') +
      fld('peBoxSigTitle', 'Title', b.signature_job_title, 'e.g. Publisher') +
      fld('peBoxSigCompany', 'Company', b.signature_company, 'e.g. SwiftSoftware') +
      fld('peBoxSigPhone', 'Phone', b.signature_phone, 'e.g. +1 305 555 0100') +
      fld('peBoxSigLine', 'Line', b.signature_line, 'one short line under the details') +
      fld('peBoxSigPs', 'P.S.', b.signature_ps_text, 'the call to action — prints only when typed') +
      fld('peBoxSigPss', 'P.P.S.', b.signature_pss_text, 'a second, softer nudge — prints only when typed') +
      '<span class="form-hint">A blank field uses the workspace value for that field. The P.S. and P.P.S. print only when typed.</span>' +
    '</div>' +
    '<div class="form-group"><label>Preview</label>' +
      '<div id="peBoxSigPreview" style="border:1px solid var(--line);border-radius:8px;padding:12px;background:#fff">' +
        '<span style="color:var(--muted);font-size:12px">Loading the signature…</span></div></div>' +
    '<div class="form-group"><label for="peBoxFwd">Forwarding</label><select id="peBoxFwd">' +
      '<option value="on"' + (b.forwarding_enabled ? ' selected' : '') + '>On</option>' +
      '<option value="off"' + (b.forwarding_enabled ? '' : ' selected') + '>Off</option></select>' +
    '<span class="form-hint">The signature is added to outbound mail from this mailbox at send time — editing a Library signature updates every address that uses it on the next send, and mail already sent is never rewritten.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peBoxSave">Save</button>');

  const modeEl = document.getElementById('peBoxSigMode');
  const libWrap = document.getElementById('peBoxSigLibWrap');
  const libEl = document.getElementById('peBoxSigLib');
  const ownWrap = document.getElementById('peBoxSigOwnWrap');
  const prevEl = document.getElementById('peBoxSigPreview');
  if (!modeEl || !libEl || !prevEl) return;

  function val(id) { const el = document.getElementById(id); return el ? String(el.value || '') : ''; }
  let seq = 0;
  async function preview() {
    const mine = ++seq;   // a slower answer for an earlier choice must never overwrite the latest
    const m = modeEl.value;
    const body = { mode: m, legacy: b.signature || '' };
    if (m === 'library') body.signature_id = libEl.value || null;
    if (m === 'custom') {
      body.full_name = val('peBoxSigName'); body.job_title = val('peBoxSigTitle');
      body.company = val('peBoxSigCompany'); body.phone = val('peBoxSigPhone');
      body.line = val('peBoxSigLine'); body.ps_text = val('peBoxSigPs'); body.pss_text = val('peBoxSigPss');
    }
    try {
      const d = await API.post('/private-email/signature/preview', body);
      if (mine !== seq) return;
      prevEl.innerHTML = (d && d.html)
        ? d.html + '<div style="margin-top:10px;font-size:12px;color:var(--muted)">' + escapeHtml(d.detail || '') + '</div>'
        : '<span style="color:var(--muted);font-size:12px">' + escapeHtml((d && d.detail) || 'Nothing would be added to messages from this address.') + '</span>';
    } catch (e) {
      if (mine !== seq) return;
      prevEl.innerHTML = '<span style="color:var(--muted);font-size:12px">Could not draw the preview: ' + escapeHtml(e.message || 'unknown error') + '</span>';
    }
  }
  function paint() {
    const m = modeEl.value;
    libWrap.style.display = m === 'library' ? '' : 'none';
    ownWrap.style.display = m === 'custom' ? '' : 'none';
    preview();
  }

  // The workspace's Library, default first (the endpoint orders it that way).
  API.get('/signatures').then(function (d) {
    const rows = (d && d.signatures) || [];
    const def = rows.filter(function (r) { return r.is_default; })[0];
    const opt = modeEl.querySelector('option[value="inherit"]');
    if (opt) opt.textContent = def ? ('Workspace default — ' + def.name) : 'Workspace default';
    if (!rows.length) {
      libEl.innerHTML = '<option value="">No signatures in the Library yet — write one in Library &rarr; Signatures</option>';
    } else {
      libEl.innerHTML = rows.map(function (r) {
        return '<option value="' + escapeHtmlAttr(r.id) + '">' + escapeHtml(r.name) + (r.is_default ? ' (default)' : '') + '</option>';
      }).join('');
      const pick = rows.filter(function (r) { return r.id === b.signature_id; })[0];
      libEl.value = (pick || def || rows[0]).id;
    }
    modeEl.value = mode0;
    paint();
  }).catch(function (e) {
    libEl.innerHTML = '<option value="">Could not load the Library: ' + escapeHtml(e.message || '') + '</option>';
    modeEl.value = mode0;
    paint();
  });

  modeEl.addEventListener('change', paint);
  libEl.addEventListener('change', preview);
  ['peBoxSigName', 'peBoxSigTitle', 'peBoxSigCompany', 'peBoxSigPhone', 'peBoxSigLine', 'peBoxSigPs', 'peBoxSigPss'].forEach(function (i) {
    const el = document.getElementById(i);
    if (el) el.addEventListener('input', preview);
  });

  const s = document.getElementById('peBoxSave');
  if (!s) return;
  s.addEventListener('click', async function () {
    s.disabled = true;
    try {
      const m = modeEl.value;
      const payload = { signature_mode: m, forwarding_enabled: val('peBoxFwd') === 'on' };
      if (m === 'library' && libEl.value) payload.signature_id = libEl.value;
      if (m === 'custom') {
        payload.signature_full_name = val('peBoxSigName');
        payload.signature_job_title = val('peBoxSigTitle');
        payload.signature_company = val('peBoxSigCompany');
        payload.signature_phone = val('peBoxSigPhone');
        payload.signature_line = val('peBoxSigLine');
        payload.signature_ps_text = val('peBoxSigPs');
        payload.signature_pss_text = val('peBoxSigPss');
      }
      await API.patch('/private-email/boxes/' + encodeURIComponent(id), payload);
      closeModal(); toast('Mailbox updated', 'success'); await loadInboxTab();
    } catch (e) { toast('Could not save: ' + e.message, 'error'); s.disabled = false; }
  });
}

function peDeactivateBox(id) {
  const b = PE.boxes.filter(function (x) { return x.id === id; })[0];
  const addr = b ? b.email_address : id;
  confirmThen('Deactivate ' + addr + '? The server marks the mailbox deprovisioned — it keeps its history and stops being usable for outbound mail.', function () {
    API.del('/private-email/boxes/' + encodeURIComponent(id))
      .then(function () { toast('Mailbox deactivated', 'success'); loadInboxTab(); })
      .catch(function (e) { toast('Could not deactivate: ' + e.message, 'error'); });
  });
}

function peEditAutoReply(id) {
  const a = PE.autoReplies.filter(function (x) { return x.id === id; })[0];
  if (!a) { toast('Auto-reply not found — reload the tab', 'error'); return; }
  showModal('Auto-reply ' + (a.name || ''),
    '<div class="form-group"><label>Subject</label><input type="text" id="peArSubject" value="' + escapeHtmlAttr(a.subject || '') + '"></div>' +
    '<div class="form-group"><label>Body (HTML)</label><textarea rows="6" id="peArBody">' + escapeHtml(a.body_html || '') + '</textarea></div>' +
    '<div class="form-group"><label>Delay (minutes)</label><input type="number" id="peArDelay" min="0" value="' + (a.delay_minutes == null ? 0 : a.delay_minutes) + '"></div>' +
    '<div class="form-group"><label>Active</label><select id="peArActive">' +
      '<option value="on"' + (a.is_active ? ' selected' : '') + '>On</option>' +
      '<option value="off"' + (a.is_active ? '' : ' selected') + '>Off</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="peArSave">Save</button>');
  const s = document.getElementById('peArSave');
  if (!s) return;
  s.addEventListener('click', async function () {
    s.disabled = true;
    try {
      await API.patch('/private-email/auto-replies/' + encodeURIComponent(id), {
        subject: String(document.getElementById('peArSubject').value || ''),
        body_html: String(document.getElementById('peArBody').value || ''),
        delay_minutes: parseInt(document.getElementById('peArDelay').value, 10) || 0,
        is_active: String(document.getElementById('peArActive').value) === 'on'
      });
      closeModal(); toast('Auto-reply updated', 'success'); await loadInboxTab();
    } catch (e) { toast('Could not save: ' + e.message, 'error'); s.disabled = false; }
  });
}

function peDeleteAutoReply(id) {
  const a = PE.autoReplies.filter(function (x) { return x.id === id; })[0];
  confirmThen('Delete the auto-reply' + (a && a.name ? ' "' + a.name + '"' : '') + '? This cannot be undone.', function () {
    API.del('/private-email/auto-replies/' + encodeURIComponent(id))
      .then(function () { toast('Auto-reply deleted', 'success'); loadInboxTab(); })
      .catch(function (e) { toast('Could not delete: ' + e.message, 'error'); });
  });
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['inbox'] = () => inboxShell();

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['email-admin'] = () => {
    return pageHeader('Private Email Admin', 'Per-tenant email limits, data retention and purge controls',
      '<button class="btn btn-danger btn-sm" data-ops="pe-purge" onclick="showPurgeModal()">🧨 Run Purge</button>') +
    '<div id="peLimitsTable" data-ops="pe-limits"><div class="loading-wrap"><div class="spinner"></div> Loading tenant overrides...</div></div>' +
    '<br>' +
    card('Tenant Retention',      '<div class="form-group"><label for="peRetTenant">Tenant</label><select id="peRetTenant" data-ops="pe-retention"></select></div>' +
      '<div class="form-group"><label for="peRetDays">Retention (days, 30–3650)</label><input type="number" id="peRetDays" min="30" max="3650" value="365"></div>' +
      '<p class="form-hint" id="peRetStatus">Pick a tenant, press “Load Current”, then save. Saving creates the override row if the tenant has none.</p>',
      '<button class="btn btn-secondary" data-ops="pe-retention-load" onclick="loadRetentionForTenant()">Load Current</button>' +
      '<button class="btn btn-primary" data-ops="pe-retention-save" onclick="saveRetentionForTenant()">Save Retention</button>') +
    '<br>' +
    card('🧨 Purge Expired Email Data', '<p style="color:var(--text-secondary)">Deletes private-email data older than each tenant’s retention window. Destructive and irreversible — the purge control always requires an explicit typed confirmation.</p>',
      '<button class="btn btn-danger" data-ops="pe-purge-open" onclick="showPurgeModal()">Open Purge Control</button>');
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['email-admin'] = async () => {
    const el = document.getElementById('peLimitsTable');
    const sel = document.getElementById('peRetTenant');
    if (!el) return;
    try {
      if (!PE_TENANTS.length) {
        try {
          const td = await API.get('/admin/tenants');
          PE_TENANTS = (td && td.tenants) || [];
        } catch(_) { PE_TENANTS = []; }
      }
      if (sel) sel.innerHTML = peTenantOptions('');
      const data = await API.get('/private-email/admin/limits');
      const list = Array.isArray(data) ? data : ((data && data.limits) || []);
      const nameOf = id => {
        const t = PE_TENANTS.filter(x => x.id === id)[0];
        return t ? (t.name || t.slug || id) : id;
      };
      const nz = v => (v === null || v === undefined) ? '—' : v;
      const rows = list.map(r => [
        escapeHtml(nameOf(r.tenant_id)),
        nz(r.retention_days) + ' days',
        escapeHtml(r.last_purged_at ? new Date(r.last_purged_at).toLocaleString() : 'never'),
        'domains ' + nz(r.max_domains) + ' · boxes ' + nz(r.max_mailboxes) + ' · aliases ' + nz(r.max_aliases_per_mailbox),
        `<button class="btn btn-ghost btn-xs" data-ops="pe-retention-row" onclick="useTenantRetention('${r.tenant_id}')">Retention</button>` +
        `<button class="btn btn-ghost btn-xs" onclick="showPurgeModal('${r.tenant_id}')">Purge</button>`
      ]);
      el.innerHTML = dataTable(['Tenant','Retention','Last purge','Limit overrides',''], rows,
        'No per-tenant email limit overrides yet — set retention below to create one.');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('the private-email settings'))}</p></div></div>`;
    }
  };
