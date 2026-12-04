/* CoreSwift admin console: the mail client half, moved out of the shell verbatim. */
// The console script already ran its first switchTab() before this widget loaded, so on the very
// first paint there was no window.inlineGuidePage to tell. Point the widget at the active tab as
// soon as it is ready.
(function () {
  var n = 0;
  (function tick() {
    if (window.inlineGuidePage && typeof STATE !== 'undefined' && STATE.activeTab) { window.inlineGuidePage(STATE.activeTab); return; }
    if (n++ < 60) setTimeout(tick, 50);
  })();
})();
// ---------------------------------------------------------------- MONITORING (platform + account)
// Reads what this console can actually measure: GET /api/health (liveness and the version the
// running binary reports, timed at load) and the /api/monitoring surface the backend has always
// served (/health = this account's health row, /thresholds = the stored thresholds). Host metrics
// (disk, memory, uptime) and the Redis/n8n processes cannot be measured from a browser session, so
// this screen prints no number for them - an unmeasured number on a health screen is worse than no
// number at all.
function monitoringShell() {
  return pageHeader('Monitoring', 'Platform liveness, account health signals and thresholds',
    '<button class="btn btn-secondary btn-sm" onclick="loadMonitoringTab()">↻ Refresh</button>') +
    '<div id="monContent"><div style="text-align:center;padding:40px;color:var(--text-muted)">Measuring the platform...</div></div>';
}
async function loadMonitoringTab() {
  const el = document.getElementById('monContent');
  if (!el) return;
  // 1. LIVE liveness measurement: the round-trip this console just made to the API.
  const t0 = (window.performance && performance.now) ? performance.now() : Date.now();
  let live = null, liveErr = null;
  try {
    const r = await fetch('/api/health', { headers: { 'Accept': 'application/json' } });
    const j = await r.json().catch(function () { return {}; });
    const t1 = (window.performance && performance.now) ? performance.now() : Date.now();
    live = { ok: r.ok, status: r.status, service: j.service || '—', version: j.version || '—', ms: Math.round(t1 - t0) };
  } catch (e) { liveErr = (e && e.message) || String(e); }
  let h = live
    ? card('Platform liveness', '<div class="config-list">' +
        '<div class="config-item"><div class="config-info"><div class="config-label">API (GET /api/health)</div>' +
          '<div class="config-hint">Measured when this panel loaded - not a stored value.</div></div>' +
          '<span class="badge badge-' + (live.ok && live.status === 200 ? 'success' : 'danger') + '">' +
          (live.ok && live.status === 200 ? '● Answering' : '● HTTP ' + live.status) + '</span></div>' +
        '<div class="config-item"><div class="config-info"><div class="config-label">Service / version</div>' +
          '<div class="config-hint">What the running binary reports about itself.</div></div>' +
          '<span class="badge">' + fh(live.service) + ' ' + fh(live.version) + '</span></div>' +
        '<div class="config-item"><div class="config-info"><div class="config-label">Round-trip</div>' +
          '<div class="config-hint">This console to the API and back.</div></div>' +
          '<span class="badge">' + live.ms + ' ms</span></div>' +
      '</div>' +
      '<p class="config-hint">Checked at ' + new Date().toLocaleTimeString() + '. Disk, memory, uptime and the Redis/n8n processes are not measured from a browser session, so no number is shown for them.</p>', '')
    : card('Platform liveness', '<div class="empty-state"><div class="empty-icon">🚨</div>' +
        '<h3>API unreachable</h3><p>' + fh(liveErr) + '</p></div>', '');
  // 2. The account-health row and the stored thresholds, both real rows.
  try {
    const health = await API.get('/monitoring/health');
    const thresholds = famList(await API.get('/monitoring/thresholds'), 'thresholds');
    h += '<br><div class="stats-grid">' +
      '<div class="stat-card accent"><div class="stat-icon">🧠</div><div class="stat-value">' +
        (health.score !== undefined && health.score !== null ? health.score : '—') +
        '</div><div class="stat-label">Account health score</div></div>' +
      '<div class="stat-card"><div class="stat-icon">🚦</div><div class="stat-value">' + fh(health.risk_level) + '</div><div class="stat-label">Risk level</div></div>' +
      '<div class="stat-card"><div class="stat-icon">📏</div><div class="stat-value">' + thresholds.length + '</div><div class="stat-label">Thresholds stored</div></div>' +
      '</div>' +
      card('Signal status', '<p style="color:var(--text-secondary);margin:0">' + fh(health.message) + '</p>', '') +
      '<br>' + card('Health thresholds',
        dataTable(['Name', 'Metric', 'Operator', 'Value', 'Risk', 'Actions'],
          thresholds.map(function (t) {
            return [fh(t.name), fh(t.metric), fh(t.operator), t.value, fh(t.risk_level),
              '<button class="btn btn-ghost btn-xs" onclick="monDeleteThreshold(\'' + t.id + '\')">Delete</button>'];
          }), 'No thresholds stored yet - add one and it appears here.'),
        '<button class="btn btn-primary btn-sm" onclick="monNewThreshold()">+ New Threshold</button>');
  } catch (e) {
    h += '<br>' + card('Account health', '<div class="empty-state"><div class="empty-icon">⚠️</div>' +
      '<h3>Could not read the monitoring surface</h3><p>' + escapeHtml((e && e.message) || String(e)) + '</p></div>', '');
  }
  el.innerHTML = h;
}
function monNewThreshold() {
  showModal('New Health Threshold',
    '<div class="form-group"><label>Name</label><input type="text" id="mhName" placeholder="No login in 14 days"></div>' +
    '<div class="form-group"><label>Entity type</label><select id="mhEntity">' +
      '<option value="contact">Contact</option><option value="company">Company</option><option value="tenant">Tenant</option></select></div>' +
    '<div class="form-group"><label>Metric</label><input type="text" id="mhMetric" placeholder="days_inactive"></div>' +
    '<div class="form-group"><label>Operator</label><select id="mhOp">' +
      '<option value="gt">&gt;</option><option value="gte">&gt;=</option><option value="lt">&lt;</option>' +
      '<option value="lte">&lt;=</option><option value="eq">=</option></select></div>' +
    '<div class="form-group"><label>Value</label><input type="number" id="mhValue" value="14"></div>' +
    '<div class="form-group"><label>Risk level</label><select id="mhRisk">' +
      '<option value="warning">Warning</option><option value="critical">Critical</option><option value="info">Info</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="monCreateThreshold()">Create</button>');
}
async function monCreateThreshold() {
  const name = (document.getElementById('mhName').value || '').trim();
  const metric = (document.getElementById('mhMetric').value || '').trim();
  if (!name || !metric) { toast('Name and metric are required', 'error'); return; }
  try {
    await API.post('/monitoring/thresholds', {
      name: name,
      entity_type: document.getElementById('mhEntity').value,
      metric: metric,
      operator: document.getElementById('mhOp').value,
      value: parseInt(document.getElementById('mhValue').value, 10) || 0,
      risk_level: document.getElementById('mhRisk').value
    });
    closeModal(); toast('Threshold created', 'success'); loadMonitoringTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function monDeleteThreshold(id) {
  API.del('/monitoring/thresholds/' + id)
    .then(function () { toast('Threshold deleted', 'success'); loadMonitoringTab(); })
    .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}

// ---------------------------------------------------------------- AUDIT LOG
// Rows are GET /api/audit (tenant-scoped, newest first). The CSV is built from exactly the rows this
// panel read, so pressing Export can never produce a file the screen did not show.
let AUDIT_ROWS = [];
async function loadAuditTab() {
  const el = document.getElementById('auditContent');
  if (!el) return;
  try {
    const res = await API.get('/audit?per_page=100');
    const rows = famList(res, 'logs');
    AUDIT_ROWS = rows;
    el.innerHTML = dataTable(['When', 'Action', 'Entity', 'Entity id', 'By', 'IP'],
      rows.map(function (r) {
        return [r.created_at ? new Date(r.created_at).toLocaleString() : '\u2014',
          fh(r.action), fh(r.entity_type),
          '<code style="font-size:.72rem">' + fh(r.entity_id ? String(r.entity_id).slice(0, 8) : '\u2014') + '</code>',
          fh(r.user_id ? String(r.user_id).slice(0, 8) : 'the platform'),
          fh(r.ip_address)];
      }), 'Nothing recorded for this workspace yet \u2014 entries appear as people change things.');
  } catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><div class="empty-state">' +
      '<div class="empty-icon">\u26a0\ufe0f</div><h3>Could not read the audit trail</h3><p>' +
      escapeHtml((e && e.message) || String(e)) + '</p></div></div></div>';
  }
}
function auditExportCsv() {
  if (!AUDIT_ROWS.length) { toast('Nothing to export yet', 'error'); return; }
  const cols = ['created_at', 'action', 'entity_type', 'entity_id', 'user_id', 'ip_address'];
  const esc = function (v) {
    v = (v === null || v === undefined) ? '' : String(v);
    return '"' + v.replace(/"/g, '""') + '"';
  };
  const csv = [cols.join(',')].concat(AUDIT_ROWS.map(function (r) {
    return cols.map(function (c) { return esc(r[c]); }).join(',');
  })).join('\n');
  const url = URL.createObjectURL(new Blob([csv], { type: 'text/csv' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = 'audit-log-' + new Date().toISOString().slice(0, 10) + '.csv';
  document.body.appendChild(a); a.click(); a.remove(); URL.revokeObjectURL(url);
  toast('Exported ' + AUDIT_ROWS.length + (AUDIT_ROWS.length === 1 ? ' entry' : ' entries'), 'success');
}


// ─────────────────────────────────────────────────────────────────────────────────────────────
// Private Email — the SHARED INBOX (kanban B200).
//
// The receiving half of this app has shipped for months: the Mailgun inbound webhook
// (POST /api/v1/webhooks/mailgun/inbound) verifies the domain's signing key, creates the contact and
// files a ticket with source='email'. What did not exist was a screen: this console's "Private Email"
// menu entry rendered a placeholder telling the operator to "connect a mail provider ... to enable
// private email SENDING and inbound routing" — on an account that already had a sending domain. So
// mail arrived, sat in `tickets`, and nobody could read or answer it from here.
//
// Every call below is an EXISTING route. Nothing on the server changed for this screen:
//   GET   /api/tickets?limit=100       -> {count, tickets:[{id,subject,description,status,priority,
//                                          created_at,source,contact_email,contact_name}]}
//   GET   /api/tickets/:id             -> {ticket, messages:[{sender_type,message,created_at}]}
//   GET   /api/private-email/boxes     -> [{id,email_address,...}]      the From identities
//   GET   /api/private-email/domains   -> [{id,domain,...}]
//   POST  /api/tickets/:id/messages    -> records the reply on the thread
//   POST  /api/private-email/send      -> {from_address,to,subject,body,in_reply_to}
//   POST /api/private-email/messages/:id/reply -> {from_address, body, mode}
//
// The tenant's own console (app.coreswiftcrm.com) has the setup half of this tab — adding a domain and
// a mailbox. This screen is the READING half, for the operator: one list of every message that
// arrived (not only the ones that became tickets), open one, reply from an address of this workspace.
// ─────────────────────────────────────────────────────────────────────────────────────────────
const PEI = { msgs: [], boxes: [], domains: [], unreadOnly: false, err: null, open: null, loaded: false };

function renderPrivateEmailInbox() {
  // ── A MAILBOX PEOPLE CAN ACTUALLY USE (David, 2026-11-20) ──────────────────────────────────────
  // It was a list and nothing else: no folders, no compose, no way to move a message. The API had all
  // of it already (folder=inbox|spam|trash|sent|drafts|archive, POST /private-email/send,
  // POST /messages/:id/move) — the screen did not offer it. Folders are tabs with their counts, and
  // Compose is a button on the panel, because "I cannot send an email from the mailbox" makes the
  // mailbox decoration.
  return pageHeader('Private Email',
    'Read the mail that arrives on your domains and reply from the address it was sent to',
    '<button class="btn btn-primary btn-sm" data-pei="compose">\u2709 Compose</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="loadPrivateEmailTab()">\uD83D\uDD03 Refresh</button>') +
    '<div id="peiFolders" style="margin-bottom:10px"></div>' +
    '<div id="peiInbox"><div class="loading-wrap"><div class="spinner"></div> Loading the shared inbox...</div></div>' +
    '<div id="peiSetup" style="margin-top:16px"></div>';
}

// The folder tabs. Counts come from the table, so a folder is never described by what one read returned.
function peiPaintFolders() {
  const el = document.getElementById('peiFolders');
  if (!el) return;
  const folders = [
    ['inbox', '\uD83D\uDCE5 Inbox'], ['unread', '\u25CF Unread'], ['sent', '\u2191 Sent'],
    ['drafts', '\u270E Drafts'], ['spam', '\u26A0 Spam'], ['trash', '\uD83D\uDDD1 Trash'], ['archive', '\uD83D\uDCE6 Archive']
  ];
  const counts = PEI.counts || {};
  el.innerHTML = folders.map(function (f) {
    const active = (PEI.folder || 'inbox') === f[0];
    const n = counts[f[0]];
    return '<button class="btn ' + (active ? 'btn-primary' : 'btn-secondary') + ' btn-sm" data-pei="folder" data-id="' + f[0] + '" style="margin:0 6px 6px 0">' +
      f[1] + (typeof n === 'number' ? ' <span style="opacity:.75">' + n + '</span>' : '') + '</button>';
  }).join('');
}

function peiWhen(d) {
  if (!d) return '';
  try { return new Date(d).toLocaleString(); } catch (e) { return String(d); }
}

function peiWho(m) {
  return (m && (m.from_name || m.from_address)) || 'Unknown sender';
}

function peiText(html) {
  if (!html) return '';
  var d = document.createElement('div');
  d.innerHTML = String(html);
  return d.textContent || '';
}

// The operator's inbox reads the MAIL ITSELF (`/api/private-email/messages`), not the ticket list.
// It used to read `/api/tickets`, which only carries the messages that became tickets — measured on
// this app 2026-11-19: the workspace held 75 messages and this screen showed 7, so any mail that
// never opened a ticket (newsletters, provider reports, a person writing to an address no ticket
// rule covers) was invisible to the operator. Same table the tenant's own mailbox reads, so the two
// screens cannot disagree about what arrived.
async function loadPrivateEmailTab() {
  const listEl = document.getElementById('peiInbox');
  if (!listEl) return;
  PEI.err = null;
  const r = await Promise.all([
    API.get('/private-email/messages?folder=' + encodeURIComponent(PEI.folder || 'inbox') + '&address=all&limit=100').catch(e => ({ __err: e })),
    API.get('/private-email/boxes').catch(() => []),
    API.get('/private-email/domains').catch(() => []),
    API.get('/private-email/messages/counts').catch(() => null)
  ]);
  const m = r[0] || {};
  if (m.__err) { PEI.err = planGateText(m.__err) || 'The inbox could not be loaded.'; PEI.msgs = []; }
  else PEI.msgs = (m.messages || []) || [];
  const b = r[1], d = r[2];
  PEI.boxes = Array.isArray(b) ? b : ((b && (b.boxes || b.items)) || []);
  PEI.domains = Array.isArray(d) ? d : ((d && (d.domains || d.items)) || []);
  PEI.counts = r[3] || null;
  PEI.loaded = true;
  peiPaintFolders();
  peiPaintList();
  peiPaintSetup();
}

function peiPaintList() {
  const el = document.getElementById('peiInbox');
  if (!el) return;
  const all = PEI.msgs || [];
  const rows = PEI.unreadOnly ? all.filter(function (x) { return !x.is_read; }) : all;
  const unread = all.filter(function (x) { return !x.is_read; }).length;
  // The list is capped (100 per read). The COUNT comes from the table, so a mailbox with more mail
  // than one read returns is never described as if the cap were the total.
  const total = (PEI.counts && typeof PEI.counts.inbox === 'number') ? PEI.counts.inbox : all.length;
  const capped = total > all.length;
  let html = '';
  if (PEI.err) {
    html += '<div class="card" style="border-left:3px solid #dc2626;padding:12px"><strong>The inbox could not be read.</strong>' +
      '<div style="margin-top:4px">' + escapeHtml(PEI.err) + '</div></div>';
  }
  html += '<div class="card">';
  html += '<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">' +
    '<div><strong>Shared inbox</strong><div style="opacity:.7;font-size:13px">' +
    total + (total === 1 ? ' message' : ' messages') +
    (unread ? ' \u00B7 ' + unread + ' unread' : ' \u00B7 all read') +
    (capped ? ' \u00B7 showing the newest ' + all.length : '') +
    ' \u00B7 every address in one box</div></div>' +
    '<label style="font-size:13px;opacity:.85;cursor:pointer"><input type="checkbox" id="peiUnreadOnly"' +
    (PEI.unreadOnly ? ' checked' : '') + ' style="margin-right:6px">Unread only</label></div>';

  if (!rows.length) {
    html += '<div style="margin-top:14px;padding:14px;border:1px dashed rgba(128,128,128,.45);border-radius:8px">' +
      '<strong>' + (PEI.unreadOnly && all.length ? 'Everything here has been read' : 'Nothing in the inbox yet') + '</strong>' +
      '<div style="margin:6px 0 8px">Incoming mail appears here as soon as the provider hands it over. Three things make that happen:</div>' +
      '<ol style="margin:0 0 8px 18px;line-height:1.6">' +
      '<li>Add the domain you receive on, then in Mailgun point its MX records at <code>mxa.mailgun.org</code> and <code>mxb.mailgun.org</code>.</li>' +
      '<li>Wait until Mailgun shows the domain as <strong>Active</strong>, then create the mailbox.</li>' +
      '<li>Email that address. It lands here within a few seconds.</li></ol>' +
      '<div style="opacity:.75">Sending and receiving are separate setups \u2014 sending can work while receiving is still being verified.</div></div>';
  } else {
    html += '<table style="width:100%;border-collapse:collapse;margin-top:12px"><thead><tr style="text-align:left;opacity:.7;font-size:13px">' +
      '<th style="padding:6px 8px">From</th><th style="padding:6px 8px">Subject</th><th style="padding:6px 8px">To</th>' +
      '<th style="padding:6px 8px">Received</th><th style="padding:6px 8px">State</th></tr></thead><tbody>';
    rows.forEach(function (t) {
      const id = escapeHtml(t.id);
      const bold = t.is_read ? '' : 'font-weight:600';
      html += '<tr class="pei-row" data-id="' + escapeHtmlAttr(String(t.id)) + '" data-pei="open" data-id2="' + escapeHtmlAttr(String(t.id)) + '" ' +
        'style="cursor:pointer;border-top:1px solid rgba(128,128,128,.28);' + bold + '">' +
        '<td style="padding:10px 8px;white-space:nowrap">' +
          (t.is_read ? '' : '<span title="unread" style="display:inline-block;width:7px;height:7px;border-radius:50%;background:#3b82f6;margin-right:7px"></span>') +
          escapeHtml(peiWho(t)) + '</td>' +
        '<td style="padding:10px 8px">' + escapeHtml(t.subject || '(no subject)') +
          (t.has_attachments ? ' <span title="has files" style="opacity:.7">\uD83D\uDCCE</span>' : '') +
          (t.preview || t.snippet ? '<div style="font-size:11.5px;opacity:.6;margin-top:2px">' + escapeHtml(String(t.preview || t.snippet).slice(0, 90)) + '</div>' : '') + '</td>' +
        '<td style="padding:10px 8px;opacity:.8">' + escapeHtml(t.address || '') + '</td>' +
        '<td style="padding:10px 8px;white-space:nowrap;opacity:.8">' + escapeHtml(peiWhen(t.received_at)) + '</td>' +
        '<td style="padding:10px 8px;white-space:nowrap">' +
          (PEI.folder === 'trash'
            ? '<button class="btn btn-ghost btn-xs" data-pei="move" data-id="' + escapeHtmlAttr(String(t.id)) + '" data-id2="inbox">Restore</button>'
            : '<button class="btn btn-ghost btn-xs" data-pei="move" data-id="' + escapeHtmlAttr(String(t.id)) + '" data-id2="spam" title="Mark as spam">Spam</button> ' +
              '<button class="btn btn-ghost btn-xs" data-pei="move" data-id="' + escapeHtmlAttr(String(t.id)) + '" data-id2="trash" title="Move to trash">Trash</button>') +
        '</td></tr>';
    });
    html += '</tbody></table>';
  }
  html += '<div id="peiDetail"></div></div>';
  el.innerHTML = html;

  const cb = document.getElementById('peiUnreadOnly');
  if (cb) cb.onchange = function () { PEI.unreadOnly = !!cb.checked; peiPaintList(); };
  // Row clicks are handled by the ONE delegated listener (data-pei="open"), so a row inside a table
  // and a button inside that row cannot both fire.
}

// Who this workspace can send from, and what it currently holds. The SETUP half lives in the
// tenant's own console (Email Domains & Sending); this panel states the current state so an
// operator reading mail knows which From addresses exist, and says where to add one.
// ── PRIVATE EMAIL: THE WORKSPACE'S OWN SETUP (David, 2026-11-20) ───────────────────────────────────
// Every step a customer needs is a control on this panel: add the domain, add mailboxes, switch
// catch-all, paste the inbound signing key, re-check DNS, and read the records with the posting
// address. Modelled on the provider-style setup page a business owner already knows: the records sit
// ON the page with their state, and the steps are numbered so "what is left" needs no explaining.
// Handlers are delegated from data attributes — no quoted inline JS, so a domain id can never break
// the markup.
function peiPaintSetup() {
  const el = document.getElementById('peiSetup');
  if (!el) return;
  const boxes = (PEI.boxes || []).map(function (b) { return escapeHtml(b.email_address || b.address || ''); }).filter(Boolean);
  const domains = PEI.domains || [];

  const btn = function (label, style, action, id) {
    return '<button class="btn ' + style + ' btn-xs" data-pei="' + action + '"' +
      (id ? ' data-id="' + escapeHtmlAttr(id) + '"' : '') + '>' + label + '</button>';
  };

  let html = '<div class="card"><strong>Domains &amp; receiving — this workspace</strong><div style="margin:10px 0">' +
    '<button class="btn btn-primary btn-sm" data-pei="add-domain">+ Add domain</button>' +
    (domains.length ? ' <button class="btn btn-secondary btn-sm" data-pei="add-box">+ Add mailbox</button>' : '') +
    '</div>';

  if (!domains.length) {
    html += '<div style="padding:14px;border-left:3px solid #f59e0b;background:rgba(245,158,11,.07);border-radius:6px">' +
      '<strong>No domain on this workspace yet — nothing can arrive.</strong>' +
      '<div style="font-size:13px;margin-top:6px;line-height:1.55">' +
      '<b>1.</b> Press <b>+ Add domain</b> and enter the domain you receive mail on. You will need that domain\'s Mailgun API key (Mailgun &rarr; Settings &rarr; API keys).<br>' +
      '<b>2.</b> The records to add at your DNS host appear right here — MX, SPF and DKIM. Add them exactly as shown.<br>' +
      '<b>3.</b> Press <b>Re-check</b> until the domain reads verified, then <b>Set key</b> with your account\'s HTTP webhook signing key (Mailgun &rarr; Settings &rarr; API Security &rarr; Show).<br>' +
      '<b>4.</b> Add a mailbox, and point your provider at the posting address shown below.<br>' +
      'Sending and receiving are separate: a domain can send as soon as it verifies, while receiving waits for step 3.' +
      '</div></div>';
  } else {
    html += '<table style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr style="text-align:left">' +
      '<th>Domain</th><th>Verified</th><th>Receiving</th><th>Catch-all</th><th></th></tr></thead><tbody>';
    domains.forEach(function (d) {
      const keyed = d.webhook_signing_key_status === 'usable';
      const receiving = (d.inbound_provider || 'mailgun') === 'none'
        ? '<span class="badge">send only</span>'
        : (keyed ? '<span class="badge badge-success">signing key set</span>'
                 : '<span class="badge badge-warning">no key — inbound refused</span>');
      html += '<tr><td><code>' + escapeHtml(d.domain || '') + '</code></td>' +
        '<td>' + (d.verified ? '<span class="badge badge-success">verified</span>' : '<span class="badge badge-warning">waiting on DNS</span>') + '</td>' +
        '<td>' + receiving + '</td>' +
        '<td>' + (d.catch_all_enabled ? 'on ' + btn('turn off', 'btn-ghost', 'catch-off', d.id)
                                     : 'off ' + btn('turn on', 'btn-ghost', 'catch-on', d.id)) + '</td>' +
        '<td style="white-space:nowrap">' + btn(keyed ? 'Rotate key' : 'Set key', 'btn-primary', 'set-key', d.id) + ' ' +
        btn('Re-check', 'btn-secondary', 'verify', d.id) +
        (keyed ? ' ' + btn('Remove key', 'btn-ghost', 'unset-key', d.id) : '') + '</td></tr>';
    });
    html += '</tbody></table>';
  }

  // ── THE THREE MAIL LANES, NAMED (2026-11-20) ────────────────────────────────────────────────
  // The app sends from three different identities (ordinary mail, automation mail, and what arrives
  // in the inbox) and the console named NONE of them — the derivation lived in the server, so an owner
  // could not tell what their automation would send from or why it was refusing. Same rule the server
  // uses: the oldest verified Mailgun domain is the account's main sending domain, and automation is
  // mg.<that domain>.
  const mailgun = domains.filter(function (d) { return (d.provider_type || 'mailgun') === 'mailgun'; });
  const verified = mailgun.filter(function (d) { return d.verified; })
    .sort(function (a, b) { return String(a.created_at || '').localeCompare(String(b.created_at || '')); });
  const mainDomain = verified.length ? (verified[0].domain || '') : '';
  const autoDomain = mainDomain ? 'mg.' + mainDomain : '';
  const laneRow = function (name, value, state, why) {
    return '<div style="display:flex;gap:10px;padding:8px 0;border-top:1px solid rgba(128,128,128,.18)">' +
      '<div style="flex:0 0 130px"><strong>' + name + '</strong></div>' +
      '<div style="flex:1"><code style="word-break:break-all">' + escapeHtml(value) + '</code>' +
      (why ? '<div style="font-size:12px;opacity:.75;margin-top:2px">' + why + '</div>' : '') + '</div>' +
      '<div style="flex:0 0 110px;text-align:right">' + state + '</div></div>';
  };
  const ok = '<span class="badge badge-success">ready</span>';
  const no = '<span class="badge badge-warning">not set up</span>';
  html += '<div class="card" style="margin-top:16px"><strong>What this workspace sends as</strong>' +
    '<div style="font-size:12.5px;opacity:.75;margin-top:2px">Three identities, three jobs. Mail sent by an automation goes out on its own subdomain so a campaign cannot damage the reputation of the address your receipts use.</div>' +
    laneRow('Ordinary mail', mainDomain ? 'noreply@' + mainDomain : 'none yet',
      mainDomain ? ok : no,
      mainDomain ? 'Replies too — if you set a Reply-To, answers come back to your inbox.'
                 : 'Verify a domain below before you rely on receipts or replies.') +
    laneRow('Automation', autoDomain || 'none yet',
      autoDomain ? ok : no,
      autoDomain ? 'Your provider must also have ' + autoDomain + ' as an active domain. It uses the same Mailgun account, so no extra key is needed.'
                 : 'Automation cannot send until a domain is verified — there is no base domain to build the subdomain from.') +
    laneRow('Inbound mail', 'the posting address below',
      domains.length ? ok : no,
      'Arrives in the shared inbox. It needs the signing key on every domain you receive on.') +
    '</div>';

  html += '<div style="margin-top:10px;font-size:12px;opacity:.75">Addresses you can reply from: ' +
    (boxes.length ? boxes.join(', ') : 'none yet') +
    '. A domain with no signing key still SENDS; it cannot receive, because nothing proves an inbound delivery came from your provider.</div></div>';

  const guideId = domains.length
    ? ((PEI.guideDomain && domains.some(function (d) { return String(d.id) === String(PEI.guideDomain); })) ? PEI.guideDomain : domains[0].id)
    : null;
  PEI.guideDomain = guideId;
  if (guideId) {
    html += '<div id="peiGuide" style="margin-top:16px"><div class="card"><div class="loading-wrap"><div class="spinner"></div> Reading this domain&rsquo;s records from your provider...</div></div></div>';
  }
  el.innerHTML = html;
  if (guideId) peiLoadGuide(guideId);
}

// The numbered checklist plus the records, on the page. Each line is done or says exactly what to do.
async function peiLoadGuide(domainId) {
  const el = document.getElementById('peiGuide');
  if (!el) return;
  const d = (PEI.domains || []).filter(function (x) { return String(x.id) === String(domainId); })[0] || {};
  let r = null;
  try { r = await API.get('/private-email/domains/' + encodeURIComponent(domainId) + '/records'); } catch (e) { r = null; }
  if (!r) { el.innerHTML = ''; return; }

  const keyed = !!r.inbound_signing_key_configured;
  const verified = !!d.verified;
  const boxes = (PEI.boxes || []).filter(function (b) { return String(b.domain_id) === String(domainId); });
  const line = function (n, ok, title, detail) {
    return '<div style="display:flex;gap:10px;padding:9px 0;border-top:1px solid rgba(128,128,128,.18)">' +
      '<div style="flex:0 0 22px;font-weight:700;color:' + (ok ? '#059669' : '#b45309') + '">' + (ok ? '&#10003;' : n) + '</div>' +
      '<div style="flex:1"><strong>' + title + '</strong>' +
      (detail ? '<div style="font-size:12.5px;opacity:.85;margin-top:2px">' + detail + '</div>' : '') +
      '</div></div>';
  };

  let recRows = '';
  (r.groups || []).forEach(function (g) {
    if (g.key === 'branded') return;
    (g.records || []).forEach(function (x) {
      recRows += '<tr><td><strong>' + escapeHtml(x.type || '') + '</strong></td>' +
        '<td><code style="word-break:break-all">' + escapeHtml(x.name || '') + '</code></td>' +
        '<td><code style="word-break:break-all">' + escapeHtml(x.value || '') + '</code>' +
        (x.purpose ? '<div style="font-size:11px;opacity:.7">' + escapeHtml(x.purpose) + '</div>' : '') + '</td>' +
        '<td>' + (x.priority == null ? '' : escapeHtml(String(x.priority))) + '</td>' +
        '<td>' + (x.valid === true ? '<span class="badge badge-success">active</span>'
                 : x.valid === false ? '<span class="badge badge-warning">waiting</span>'
                 : '<span class="badge">add this</span>') + '</td>' +
        '<td><button class="btn btn-ghost btn-xs" data-copy="' + escapeHtmlAttr(x.value || '') + '">Copy</button></td></tr>';
    });
  });

  el.innerHTML = '<div class="card"><strong>Set up ' + escapeHtml(d.domain || 'this domain') + '</strong>' +
    '<div style="margin-top:6px">' +
    line(1, true, 'Domain added', escapeHtml(d.domain || '')) +
    line(2, verified, 'DNS records added and verified',
      verified ? 'Your provider reports this domain as active.'
               : 'Add the records below at your DNS host, then press Re-check. This is the step that usually takes longest — DNS can take a while to appear.') +
    line(3, keyed, 'Inbound signing key set',
      keyed ? 'Inbound deliveries are authenticated.'
            : 'Without this the domain accepts nothing: your provider posts the mail and CoreSwift refuses it, because nothing proves where it came from.') +
    line(4, boxes.length > 0, 'At least one mailbox',
      boxes.length ? escapeHtml(boxes.map(function (b) { return b.email_address; }).join(', ')) : 'An address on this domain you can read and reply from.') +
    line(5, keyed && verified && boxes.length > 0, 'Point your provider at the posting address',
      'In Mailgun this domain&rsquo;s receiving forwards to the address below. It is the same address for every workspace.') +
    '</div>' +
    '<div style="margin-top:8px;font-size:12px;background:rgba(128,128,128,.08);padding:8px;border-radius:6px;word-break:break-all">' +
    '<strong>Posting address:</strong> <code>' + escapeHtml(r.inbound_webhook_url || '') + '</code> ' +
    '<button class="btn btn-ghost btn-xs" data-copy="' + escapeHtmlAttr(r.inbound_webhook_url || '') + '">Copy</button></div>' +
    '<div style="margin-top:10px">' + '<button class="btn btn-primary btn-xs" data-pei="set-key" data-id="' + escapeHtmlAttr(domainId) + '">' + (keyed ? 'Rotate key' : 'Set key') + '</button> ' +
    '<button class="btn btn-secondary btn-xs" data-pei="verify" data-id="' + escapeHtmlAttr(domainId) + '">Re-check</button> ' +
    '<button class="btn btn-secondary btn-xs" data-pei="add-box">Add mailbox</button></div>' +
    (recRows
      ? '<h4 style="margin:16px 0 4px">The records to add</h4>' +
        '<table style="width:100%;border-collapse:collapse;font-size:12.5px"><thead><tr style="text-align:left">' +
        '<th>Type</th><th>Name</th><th>Value</th><th>Priority</th><th>Status</th><th></th></tr></thead><tbody>' +
        recRows + '</tbody></table>' +
        '<p style="font-size:12px;opacity:.7;margin-top:6px">Mail records stay DNS-only (grey cloud). Add them exactly as shown, then press Re-check.</p>'
      : '<p style="font-size:12px;opacity:.8;margin-top:10px">Your provider reports no records for this domain — if it is verified there, DNS is already done.</p>') +
    '</div>';
}

// One delegated listener for every control in this panel.
document.addEventListener('click', function (ev) {
  const t = ev.target.closest ? ev.target.closest('[data-pei]') : null;
  if (!t) return;
  const action = t.getAttribute('data-pei');
  const id = t.getAttribute('data-id');
  const id2 = t.getAttribute('data-id2');
  if (action === 'folder') { PEI.folder = id; loadPrivateEmailTab(); }
  else if (action === 'compose') peiCompose();
  else if (action === 'move') peiMove(id, id2);
  else if (action === 'open') peiOpen(id2 || id);
  else if (action === 'add-domain') peiAddDomain();
  else if (action === 'add-box') peiAddBox();
  else if (action === 'set-key') peiSetKey(id);
  else if (action === 'verify') peiVerifyDomain(id);
  else if (action === 'unset-key') peiRemoveKey(id);
  else if (action === 'catch-on') peiCatchAll(id, true);
  else if (action === 'catch-off') peiCatchAll(id, false);
});

// Compose. From-address is one of this workspace's own mailboxes, so nothing can be sent from an
// address the account does not own.
function peiCompose() {
  const boxes = (PEI.boxes || []).filter(function (b) { return (b.status || 'active') === 'active'; });
  if (!boxes.length) {
    toast('Add a mailbox first — a message has to be sent FROM one of your addresses.', 'error');
    return;
  }
  const opts = boxes.map(function (b) {
    return '<option value="' + escapeHtmlAttr(b.email_address) + '">' + escapeHtml(b.email_address) + '</option>';
  }).join('');
  showModal('Compose',
    '<div class="form-group"><label>From</label><select id="peiFrom" style="width:100%">' + opts + '</select></div>' +
    '<div class="form-group"><label>To</label><input id="peiTo" type="email" autocomplete="off" style="width:100%"></div>' +
    '<div class="form-group"><label>Subject</label><input id="peiSubject" autocomplete="off" style="width:100%"></div>' +
    '<div class="form-group"><label>Message</label><textarea id="peiBody" rows="8" style="width:100%"></textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="peiSend()">Send</button>');
}

async function peiSend() {
  const from = document.getElementById('peiFrom').value;
  const to = (document.getElementById('peiTo').value || '').trim();
  const subject = (document.getElementById('peiSubject').value || '').trim();
  const body = (document.getElementById('peiBody').value || '');
  if (!to || to.indexOf('@') < 1) { toast('Enter a valid To address.', 'error'); return; }
  if (!subject) { toast('Give it a subject.', 'error'); return; }
  if (!body.trim()) { toast('Write something first.', 'error'); return; }
  try {
    await API.post('/private-email/send', { from_address: from, to: to, subject: subject, body: body });
    closeModal();
    toast('Sent.');
    PEI.folder = 'sent'; loadPrivateEmailTab();
  } catch (e) { toast('Could not send: ' + (planGateText(e) || e.message), 'error'); }
}

// Move a message to spam / trash / archive, or back to the inbox. The route is the same one the
// customer's own client uses.
async function peiMove(messageId, folder) {
  if (!messageId || !folder) return;
  try {
    await API.post('/private-email/messages/' + encodeURIComponent(messageId) + '/move', { folder: folder });
    toast('Moved to ' + folder + '.');
    loadPrivateEmailTab();
  } catch (e) { toast('Could not move it: ' + (planGateText(e) || e.message), 'error'); }
}

function peiAddDomain() {
  showModal('Add a domain',
    '<p style="font-size:13px;opacity:.85">The domain you want to receive on. It must be in your Mailgun account, or addable with the key below.</p>' +
    '<div class="form-group"><label>Domain</label><input id="peiNewDomain" placeholder="yourdomain.com" autocomplete="off" style="width:100%"></div>' +
    '<div class="form-group"><label>Label (optional)</label><input id="peiNewLabel" placeholder="Support" autocomplete="off" style="width:100%"></div>' +
    '<div class="form-group"><label>Mailgun API key</label><input id="peiNewKey" type="password" autocomplete="off" placeholder="key-... (Mailgun, Settings, API keys)" style="width:100%">' +
    '<div style="font-size:12px;opacity:.75;margin-top:4px">Used to create and verify this domain. Stored sealed. Not the webhook signing key.</div></div>' +
    '<div class="form-group"><label>Region</label><select id="peiNewRegion"><option value="us">US</option><option value="eu">EU</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="peiSaveDomain()">Add domain</button>');
}

async function peiSaveDomain() {
  const domain = (document.getElementById('peiNewDomain').value || '').trim().toLowerCase();
  const label = (document.getElementById('peiNewLabel').value || '').trim();
  const apiKey = (document.getElementById('peiNewKey').value || '').trim();
  const region = document.getElementById('peiNewRegion').value || 'us';
  if (!domain) { toast('Enter the domain.', 'error'); return; }
  if (!apiKey) { toast('Paste the Mailgun API key for this account.', 'error'); return; }
  try {
    const body = { domain: domain, mailgun_api_key: apiKey, mailgun_region: region };
    if (label) body.label = label;
    const r = await API.post('/private-email/domains', body);
    closeModal();
    toast('Domain added. The records to add are on the page now.');
    const d = (r && (r.domain || r)) || {};
    if (d.id) PEI.guideDomain = d.id;
    loadPrivateEmailTab();
  } catch (e) { toast('Could not add the domain: ' + (planGateText(e) || e.message), 'error'); }
}

function peiAddBox() {
  const domains = PEI.domains || [];
  const opts = domains.map(function (d) { return '<option value="' + escapeHtmlAttr(d.id) + '">' + escapeHtml(d.domain || '') + '</option>'; }).join('');
  showModal('Add a mailbox',
    '<div class="form-group"><label>Domain</label><select id="peiBoxDomain" style="width:100%">' + opts + '</select></div>' +
    '<div class="form-group"><label>Address (before the @)</label><input id="peiBoxLocal" placeholder="support" autocomplete="off" style="width:100%"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="peiSaveBox()">Add mailbox</button>');
}

async function peiSaveBox() {
  const domainId = document.getElementById('peiBoxDomain').value;
  const local = (document.getElementById('peiBoxLocal').value || '').trim().toLowerCase();
  if (!local) { toast('Enter the address part before the @.', 'error'); return; }
  try {
    await API.post('/private-email/boxes', { domain_id: domainId, local_part: local });
    closeModal();
    toast('Mailbox added.');
    loadPrivateEmailTab();
  } catch (e) { toast('Could not add the mailbox: ' + (planGateText(e) || e.message), 'error'); }
}

async function peiCatchAll(domainId, want) {
  try {
    await API.patch('/private-email/domains/' + encodeURIComponent(domainId), { catch_all_enabled: !!want });
    toast(want ? 'Catch-all on — every address on that domain now arrives.' : 'Catch-all off.');
    loadPrivateEmailTab();
  } catch (e) { toast(planGateText(e) || e.message, 'error'); }
}

// Paste (or rotate) the inbound signing key.
function peiSetKey(domainId) {
  const d = (PEI.domains || []).filter(function (x) { return String(x.id) === String(domainId); })[0] || {};
  const dom = d.domain || 'this domain';
  showModal('Inbound signing key — ' + escapeHtml(dom),
    '<p style="font-size:13px;opacity:.85">Mailgun signs every inbound delivery with your account&rsquo;s <strong>HTTP webhook signing key</strong> (Mailgun &rarr; Settings &rarr; API Security &rarr; Show). It is account-wide, so one value covers every domain. Without it, every delivery for this domain is refused.</p>' +
    '<div class="form-group"><label>Webhook signing key</label><input id="peiKeyInput" type="password" autocomplete="off" style="width:100%"></div>' +
    (d.webhook_signing_key_status === 'usable'
      ? '<p style="font-size:12px;opacity:.75">A key is stored (' + escapeHtml(String(d.webhook_signing_key_length || 0)) + ' characters). Saving a new one rotates it.</p>' : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="peiSaveKey()">Save key</button>');
  window.__peiKeyDomain = domainId;
}

async function peiSaveKey() {
  const domainId = window.__peiKeyDomain;
  const input = document.getElementById('peiKeyInput');
  const value = (input && input.value || '').trim();
  if (!value) { toast('Paste the key first.', 'error'); return; }
  try {
    await API.patch('/private-email/domains/' + encodeURIComponent(domainId), { webhook_signing_key: value });
    closeModal();
    toast('Signing key saved — deliveries can now be authenticated.');
    loadPrivateEmailTab();
  } catch (e) { toast('Could not save the key: ' + (planGateText(e) || e.message), 'error'); }
}

// Remove the signing key. Needed because a WRONG key is worse than no key: with no key the receiver
// authenticates on the platform token, while a wrong key refuses every delivery.
async function peiRemoveKey(domainId) {
  if (!confirm('Remove the stored signing key for this domain?')) return;
  try {
    await API.patch('/private-email/domains/' + encodeURIComponent(domainId), { webhook_signing_key: null });
    toast('Signing key removed.');
    loadPrivateEmailTab();
  } catch (e) { toast('Could not remove the key: ' + (planGateText(e) || e.message), 'error'); }
}

async function peiVerifyDomain(domainId) {
  try {
    await API.post('/private-email/domains/' + encodeURIComponent(domainId) + '/verify', {});
    toast('Re-checked with the provider.');
    loadPrivateEmailTab();
  } catch (e) { toast('Re-check failed: ' + (planGateText(e) || e.message), 'error'); }
}

async function peiOpen(id) {
  const d = document.getElementById('peiDetail');
  if (!d) return;
  const t = (PEI.msgs || []).find(function (x) { return String(x.id) === String(id); }) || { id: id };
  PEI.open = id;
  d.innerHTML = '<div style="margin-top:14px;padding:14px;border:1px solid rgba(128,128,128,.35);border-radius:8px">' +
    '<div class="loading-wrap"><div class="spinner"></div> Opening the message...</div></div>';

  let full = null;
  try { full = await API.get('/private-email/messages/' + encodeURIComponent(id)); } catch (e) {
    d.innerHTML = '<div style="margin-top:14px;padding:14px;border-left:3px solid #dc2626"><strong>The message could not be opened.</strong>' +
      '<div style="margin-top:4px">' + escapeHtml(planGateText(e)) + '</div></div>';
    return;
  }
  if (!full) full = t;
  const f = full || {};
  const body = f.body_plain || peiText(f.body_html) || t.snippet || '';
  const boxOpts = (PEI.boxes || []).map(function (b) {
    const a = b.email_address || b.address || '';
    return '<option value="' + escapeHtml(a) + '">' + escapeHtml(a) + '</option>';
  }).join('');
  const files = (f.attachments || []);
  const fileLine = files.length
    ? '<div style="margin:8px 0;font-size:13px;opacity:.85">\uD83D\uDCCE ' +
      files.map(function (x) { return escapeHtml(x.filename || x.name || 'file'); }).join(', ') + '</div>'
    : '';

  d.innerHTML = '<div style="margin-top:14px;padding:14px;border:1px solid rgba(128,128,128,.35);border-radius:8px">' +
    '<div style="display:flex;justify-content:space-between;gap:12px;flex-wrap:wrap;align-items:start">' +
    '<div><h3 style="margin:0 0 2px">' + escapeHtml(f.subject || '(no subject)') + '</h3>' +
    '<div style="opacity:.75;font-size:13px">From ' + escapeHtml(f.from_address || peiWho(t)) +
    ' to ' + escapeHtml(f.to_address || f.address || t.address || '') +
    ' \u00B7 ' + escapeHtml(peiWhen(f.received_at || t.received_at)) + '</div></div>' +
    '<button class="btn btn-secondary btn-sm" id="peiClose">Close</button></div>' +
    '<div style="white-space:pre-wrap;margin:12px 0;max-height:420px;overflow:auto">' + escapeHtml(body) + '</div>' +
    fileLine +
    '<div style="margin-top:10px"><label style="display:block;font-size:12px;opacity:.75;margin-bottom:4px">Reply as</label>' +
    (boxOpts ? '<select id="peiFrom" style="margin-bottom:8px">' + boxOpts + '</select>'
      : '<div style="margin-bottom:8px;color:#b45309">No mailbox is set up for this workspace, so there is no address to reply from. Add one under Email Domains &amp; Sending.</div>') +
    '<textarea id="peiText" rows="4" placeholder="Write your reply..." style="width:100%;margin-bottom:8px"></textarea>' +
    '<button class="btn btn-primary" id="peiSend"' + (boxOpts ? '' : ' disabled') + '>Send reply</button>' +
    ' <span id="peiMsg" style="margin-left:8px"></span></div></div>';

  const cl = document.getElementById('peiClose');
  if (cl) cl.onclick = function () { d.innerHTML = ''; PEI.open = null; };
  const send = document.getElementById('peiSend');
  if (send) send.onclick = function () { peiSendReply(id, f, boxOpts); };
}

async function peiSendReply(id, t, boxOpts) {
  const btn = document.getElementById('peiSend');
  const msg = document.getElementById('peiMsg');
  const fromEl = document.getElementById('peiFrom');
  const bodyEl = document.getElementById('peiText');
  const from = fromEl ? fromEl.value : '';
  const body = bodyEl ? bodyEl.value.trim() : '';
  if (!from) { if (msg) msg.textContent = 'Add a mailbox first.'; return; }
  if (!body) { if (msg) msg.textContent = 'Write a reply first.'; return; }
  btn.disabled = true;
  if (msg) msg.textContent = 'Sending...';
  try {
    await API.post('/private-email/messages/' + encodeURIComponent(id) + '/reply', {
      from_address: from, body: body, mode: 'reply'
    });
  } catch (e) {
    if (msg) msg.textContent = 'Not sent: ' + planGateText(e);
    btn.disabled = false;
    return;
  }
  if (msg) msg.textContent = 'Sent \u2713';
  if (bodyEl) bodyEl.value = '';
  btn.disabled = false;
}

TAB_RENDERERS['inbox'] = renderPrivateEmailInbox;
TAB_LOADERS['inbox'] = loadPrivateEmailTab;

// ── Submit Feedback (kanban B209, t_2b4e36f9) ─────────────────────────────────────────────
// A "Submit Feedback" button visible on every screen. It captures WHO (the signed-in session),
// WHICH ACCOUNT (the session's aid), WHICH APP (CoreSwift, recorded server-side) and WHICH SCREEN
// (STATE.activeTab) — so nothing arrives anonymous or untraceable. The team reads it on the
// platform-only Feedback tab. Linked Updates + Roadmap open the one canonical URL fleet-wide.
(function () {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.id = 'feedbackFab';
  btn.setAttribute('aria-label', 'Submit feedback');
  btn.style.cssText = 'position:fixed;right:20px;bottom:20px;z-index:9000;display:flex;align-items:center;gap:8px;background:var(--accent,#2563eb);color:#fff;border:none;border-radius:28px;padding:12px 18px;font-size:.9rem;font-weight:600;cursor:pointer;box-shadow:0 4px 16px rgba(0,0,0,.25);font-family:inherit';
  btn.innerHTML = '💬 Feedback';
  btn.onclick = openFeedbackModal;
  document.body.appendChild(btn);
})();

function openFeedbackModal() {
  if (!STATE.token) { toast('Sign in to send feedback', 'error'); return; }
  const screen = String(STATE.activeTab || '');
  const body = '<div class="feedback-form">'
    + '<p style="color:var(--text-secondary);font-size:.85rem;margin:0 0 12px">Tell us what is on your mind — an idea, a bug, or a complaint. It is sent with your account and the screen you are on, so we can follow up.</p>'
    + '<div style="display:flex;gap:8px;margin-bottom:12px;flex-wrap:wrap">'
    + '<button type="button" class="btn btn-secondary btn-sm" data-kind="idea" onclick="selectFeedbackKind(\'idea\', this)">💡 Idea</button>'
    + '<button type="button" class="btn btn-secondary btn-sm" data-kind="bug" onclick="selectFeedbackKind(\'bug\', this)">🐞 Bug</button>'
    + '<button type="button" class="btn btn-secondary btn-sm" data-kind="complaint" onclick="selectFeedbackKind(\'complaint\', this)">⚠️ Complaint</button>'
    + '</div>'
    + '<div style="font-size:.75rem;color:var(--text-muted);margin-bottom:6px">Screen: ' + escapeHtml(screen) + '</div>'
    + '<textarea id="feedbackMsg" rows="5" style="width:100%;box-sizing:border-box;padding:10px;border:1px solid var(--border);border-radius:var(--radius);background:var(--bg-card);color:var(--text-primary);font-family:inherit" placeholder="What happened, or what should we build?"></textarea>'
    + '</div>';
  const footer = '<button class="btn btn-secondary" onclick="closeModal()">Cancel</button>'
    + '<button class="btn btn-primary" id="feedbackSendBtn" onclick="submitFeedback()">Send feedback</button>';
  showModal('Submit Feedback', body, footer, false);
  window.__feedbackKind = 'idea';
}

function selectFeedbackKind(kind, el) {
  window.__feedbackKind = kind;
  document.querySelectorAll('[data-kind]').forEach(function (b) {
    b.style.background = (b === el) ? 'var(--accent)' : '';
    b.style.color = (b === el) ? '#fff' : '';
    b.style.borderColor = (b === el) ? 'var(--accent)' : '';
  });
}

async function submitFeedback() {
  const msg = document.getElementById('feedbackMsg');
  const btn = document.getElementById('feedbackSendBtn');
  if (!msg || !msg.value.trim()) { toast('Please write a message', 'error'); return; }
  const kind = window.__feedbackKind || 'idea';
  if (btn) btn.disabled = true;
  try {
    await API.call('POST', '/feedback', { kind: kind, screen: String(STATE.activeTab || ''), message: msg.value.trim() });
    closeModal();
    toast('Thanks — your feedback was sent', 'success');
  } catch (e) {
    if (btn) btn.disabled = false;
    toast('Could not send: ' + (e.message || 'please try again'), 'error');
  }
}

// ── Feedback tab (platform operator read) ────────────────────────────────────────────────
TAB_RENDERERS['feedback'] = function () {
  return pageHeader('Feedback', 'What customers told us — idea, bug or complaint, with the account, person, app and screen it came from.')
    + '<div id="feedbackList"><div class="loading-wrap"><div class="spinner"></div> Loading feedback...</div></div>';
};
TAB_LOADERS['feedback'] = loadFeedbackTab;

// The AI Assistant panel's load (the renderer above is aiShell()).
TAB_LOADERS['ai-assistant'] = loadAiTab;

async function loadFeedbackTab() {
  const wrap = document.getElementById('feedbackList');
  if (!wrap) return;
  try {
    const data = await API.get('/feedback');
    const items = (data && data.feedback) || [];
    if (!items.length) {
      wrap.innerHTML = '<div class="card" style="text-align:center;padding:40px;color:var(--text-muted)">No feedback yet.</div>';
      return;
    }
    let h = '';
    items.forEach(function (f) {
      const who = [f.name, f.email].filter(Boolean).join(' · ') || 'unknown';
      const st = String(f.status || 'open').toLowerCase();
      const ink = st === 'resolved' ? '#15803d' : st === 'reviewed' ? '#2563eb' : '#b45309';
      h += '<div class="card" style="margin-bottom:12px" data-fb-id="' + escapeHtml(String(f.id)) + '">'
        + '<div style="display:flex;justify-content:space-between;gap:12px;margin-bottom:6px;flex-wrap:wrap">'
        + '<strong>' + escapeHtml(f.kind) + '</strong>'
        + '<span style="color:var(--text-muted);font-size:.75rem">' + escapeHtml(f.app) + ' · ' + escapeHtml(f.screen) + ' · ' + escapeHtml(f.created_at) + '</span>'
        + '</div>'
        + '<p style="margin:0 0 6px;white-space:pre-wrap">' + escapeHtml(f.message) + '</p>'
        + '<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">'
        + '<div style="color:var(--text-muted);font-size:.78rem">' + escapeHtml(who) + '</div>'
        + '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">'
        + '<span style="font-size:.72rem;font-weight:700;color:' + ink + ';border:1px solid ' + ink + ';border-radius:999px;padding:2px 8px">' + escapeHtml(st) + '</span>'
        + (st === 'reviewed' ? '' : '<button class="btn btn-secondary" style="font-size:.75rem;padding:4px 10px" data-status="reviewed" onclick="setFeedbackStatus(this)">Mark reviewed</button>')
        + (st === 'resolved' ? '' : '<button class="btn btn-primary" style="font-size:.75rem;padding:4px 10px" data-status="resolved" onclick="setFeedbackStatus(this)">Resolve</button>')
        + (st === 'open' ? '' : '<button class="btn btn-secondary" style="font-size:.75rem;padding:4px 10px" data-status="open" onclick="setFeedbackStatus(this)">Reopen</button>')
        + '</div></div>'
        + '</div>';
    });
    wrap.innerHTML = h;
  } catch (e) {
    wrap.innerHTML = '<div class="card" style="text-align:center;padding:40px;color:var(--error)">Failed to load feedback: ' + escapeHtml(e.message) + '</div>';
  }
}

// Move ONE item along the queue. The row is the record; this only changes its state, so the
// operator can tell "read it" from "still waiting" without keeping that answer in their head.
async function setFeedbackStatus(btn) {
  const holder = btn.closest('[data-fb-id]');
  const id = holder && holder.getAttribute('data-fb-id');
  const status = btn.getAttribute('data-status');
  if (!id || !status) return;
  btn.disabled = true;
  try {
    await API.call('PATCH', '/feedback/' + id, { status: status });
    toast('Feedback marked ' + status, 'success');
    await loadFeedbackTab();
  } catch (e) {
    btn.disabled = false;
    toast('Could not update: ' + (e.message || 'please try again'), 'error');
  }
}
