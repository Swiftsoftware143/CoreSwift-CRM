/* CoreSwift console module: client-portal
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ── CLIENTS & PORTAL (kanban t_43877c1d) ────────────────────────────────────────────────────────
// The client portal's API shipped with NO screen: a tenant could not invite a client, resend the
// link, take access away, or hand the sign-in link over by hand. This is that screen.
//
// Reads ONE endpoint: GET /api/portal-admin/clients —
//   { domain, portal_url, entitled, invites_per_hour,
//     clients:[{contact_id,name,email,state,last_sign_in_at,expires_at,last_sent_at,
//               last_sent_action,last_sent_by,files}],
//     activity:[{at,action,email,actor}] }
// `state` is DERIVED server-side from portal_login_tokens (active | invited | expired | not_invited)
// — the panel never works it out from a date, so it cannot disagree with the row that decides access.
//
// Three actions share ONE writer, POST /api/portal-admin/invite { email, send }:
//   Invite / Resend  send:true        — invalidates the previous link, mints one, emails it
//   Copy link        send:false       — same, hands the link back instead of mailing it
// and POST /api/portal-admin/revoke { email } ends the outstanding link AND any open session.
// Every send is capped at three per client per hour and recorded in the audit trail, so the
// Activity list answers "did we send it?" with a name and a time.
let CPORTAL = { data: null, files: null, filesBy: null, query: '', state: '' };

TAB_RENDERERS['client-portal'] = () => {
  // The markup is rebuilt empty on every visit, so the filter must start empty too — otherwise the
  // table would be filtered by a query the (fresh) box does not show.
  CPORTAL.query = ''; CPORTAL.state = '';
  return pageHeader('Clients & portal',
    'Give a client their own sign-in to your portal — and see, per client, whether they were sent one, used it, or never had one') +
  '<div id="cportalStatus" style="margin:0 0 12px;color:var(--text-secondary)"></div>' +
  '<div id="cportalAddress"></div>' +
  '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
    '<h3 style="margin:0 0 4px">Give a client their portal</h3>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">' +
      'Type the email address of one of your contacts. They receive a one-use sign-in link, ' +
      'branded as your business, that expires in 30 minutes. The link in their last email stops ' +
      'working the moment you send a new one.</p>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
      '<input type="email" id="cportalEmail" class="input" placeholder="client@example.com" ' +
        'style="flex:1;min-width:240px" onkeydown="if(event.key===\'Enter\')cportalInviteFromForm()">' +
      '<button class="btn btn-primary" data-ops="cportal-invite" onclick="cportalInviteFromForm()">Send sign-in link</button>' +
      '<button class="btn btn-secondary" data-ops="cportal-copy-new" onclick="cportalCopyFromForm()">Copy a link instead</button>' +
    '</div>' +
  '</div></div>' +
  '<div class="card" id="cportalFilterCard" style="margin-bottom:12px;display:none"><div class="card-body" style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
    '<input type="search" id="cportalSearch" class="input" placeholder="Search by name or email" style="flex:1;min-width:220px" oninput="cportalApplyFilter()">' +
    '<select id="cportalState" class="input" style="width:auto" onchange="cportalApplyFilter()" aria-label="Filter by portal state">' +
      '<option value="">Everyone</option>' +
      '<option value="invited">Link ready</option>' +
      '<option value="active">Signed in</option>' +
      '<option value="expired">Expired</option>' +
      '<option value="revoked">Access withdrawn</option>' +
      '<option value="not_invited">Not invited</option>' +
    '</select>' +
    '<span id="cportalCount" style="font-size:13px;color:var(--text-secondary)"></span>' +
  '</div></div>' +
  '<div id="cportalPanel"><div class="loading-wrap"><div class="spinner"></div> Loading your clients...</div></div>' +
  '<div id="cportalActivity"></div>';
};

TAB_LOADERS['client-portal'] = async () => { await loadClientPortalTab(); };

function cportalWhen(iso) {
  if (!iso) return '';
  try {
    return new Date(iso).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  } catch (e) { return ''; }
}

function cportalSay(text, isError) {
  const el = document.getElementById('cportalStatus');
  if (!el) return;
  el.textContent = text || '';
  el.style.color = isError ? 'var(--error)' : 'var(--text-secondary)';
}

function cportalStateBadge(c) {
  if (c.state === 'active') {
    return '<span class="badge badge-success">Signed in</span>' +
      (c.last_sign_in_at ? '<div style="font-size:12px;color:var(--text-secondary);margin-top:3px">last ' + escapeHtml(cportalWhen(c.last_sign_in_at)) + '</div>' : '');
  }
  if (c.state === 'invited') {
    return '<span class="badge badge-primary">Link ready</span>' +
      (c.expires_at ? '<div style="font-size:12px;color:var(--text-secondary);margin-top:3px">expires ' + escapeHtml(cportalWhen(c.expires_at)) + '</div>' : '');
  }
  if (c.state === 'revoked') {
    return '<span class="badge badge-error">Access withdrawn</span>' +
      '<div style="font-size:12px;color:var(--text-secondary);margin-top:3px">their link and session were ended</div>';
  }
  if (c.state === 'expired') {
    return '<span class="badge badge-warning">Expired</span>' +
      '<div style="font-size:12px;color:var(--text-secondary);margin-top:3px">link ran out — resend one</div>';
  }
  return '<span class="badge">Not invited</span>';
}

function cportalSentLine(c) {
  if (!c.last_sent_at) return '<span style="color:var(--text-secondary)">—</span>';
  const what = (c.last_sent_action || '').replace('portal.', '');
  const verb = what === 'invite' ? 'Invited' : what === 'resend' ? 'Resent' : what === 'copy_link' ? 'Link copied' : what === 'revoke' ? 'Access withdrawn' : what;
  return escapeHtml(verb) + ' ' + escapeHtml(cportalWhen(c.last_sent_at)) +
    (c.last_sent_by ? '<div style="font-size:12px;color:var(--text-secondary);margin-top:2px">by ' + escapeHtml(c.last_sent_by) + '</div>' : '');
}

function cportalPaint(data) {
  CPORTAL.data = data;
  const entitled = !!(data && data.entitled);
  const domain = data && data.domain;
  const addressBox = document.getElementById('cportalAddress');
  if (addressBox) {
    if (!domain) {
      addressBox.innerHTML = '<div class="card" style="margin-bottom:16px;border-left:3px solid var(--warning)"><div class="card-body">' +
        '<strong>One step first: your portal address.</strong>' +
        '<p style="color:var(--text-secondary);font-size:13px;margin:6px 0 10px">The sign-in link has to point at a hostname that answers. Set it on the Branding screen — it is the business\'s own domain, and the portal opens at portal.&lt;your domain&gt;.</p>' +
        '<button class="btn btn-secondary" onclick="switchTab(\'branding\')">Open Branding</button>' +
        '</div></div>';
    } else {
      let h = '<div class="card" style="margin-bottom:16px"><div class="card-body" style="display:flex;gap:12px;flex-wrap:wrap;align-items:center">' +
        '<div style="flex:1;min-width:240px"><strong>Your portal</strong>' +
        '<div style="font-family:ui-monospace,monospace;font-size:13px;margin-top:2px">' + escapeHtml(data.portal_url || ('https://portal.' + domain)) + '</div>' +
        '<div style="color:var(--text-secondary);font-size:12px;margin-top:4px">Your clients sign in there with the link you send — no password to remember.</div>' +
        '<div id="cportalStorage" style="color:var(--text-secondary);font-size:12px;margin-top:2px"></div></div>' +
        '<button class="btn btn-ghost btn-sm" onclick="cportalCopyText(' + JSON.stringify(data.portal_url || ('https://portal.' + domain)).replace(/"/g, '&quot;') + ')">Copy portal address</button>' +
        '</div></div>';
      if (!entitled) {
        h += '<div class="card" style="margin-bottom:16px;border-left:3px solid var(--warning)"><div class="card-body">' +
          '<strong>The client portal is not included in this workspace\'s plan.</strong>' +
          '<p style="color:var(--text-secondary);font-size:13px;margin:6px 0 0">Inviting a client is refused until the portal is on your plan. ' +
          'Your platform operator can add it to your plan, or grant it to this workspace alone — nothing here can be worked around by trying again.</p>' +
          '</div></div>';
      }
      addressBox.innerHTML = h;
      cportalLoadStorage();
    }
  }
  const panel = document.getElementById('cportalPanel');
  if (!panel) return;
  const filterCard = document.getElementById('cportalFilterCard');
  const clients = (data && Array.isArray(data.clients)) ? data.clients : [];
  if (filterCard) filterCard.style.display = clients.length > 1 ? '' : 'none';
  cportalRenderTable();
  const act = document.getElementById('cportalActivity');
  if (act) {
    const rows = (data && Array.isArray(data.activity)) ? data.activity : [];
    let h = '<div class="card" style="margin-top:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Who sent what, and when</h3>' +
      '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">' +
        'Every invite, resend, copied link and revocation in this workspace, newest first. ' +
        'This is the answer to “did we send it?” — a person and a time, not a guess.</p>';
    if (!rows.length) {
      h += '<p style="color:var(--text-secondary);margin:0">Nothing sent yet.</p>';
    } else {
      h += '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse">' +
        '<thead><tr><th style="text-align:left">When</th><th style="text-align:left">What</th><th style="text-align:left">Client</th><th style="text-align:left">By</th></tr></thead><tbody>';
      rows.forEach(function (a) {
        const what = (a.action || '').replace('portal.', '');
        const label = what === 'invite' ? 'Sign-in link sent' : what === 'resend' ? 'New link sent (old one cancelled)'
          : what === 'copy_link' ? 'Link copied to send by hand' : what === 'revoke' ? 'Portal access withdrawn' : what;
        h += '<tr><td style="font-size:12px;white-space:nowrap">' + escapeHtml(cportalWhen(a.at)) + '</td>' +
          '<td>' + escapeHtml(label) + '</td>' +
          '<td style="font-size:13px">' + escapeHtml(a.email || '—') + '</td>' +
          '<td style="font-size:13px">' + escapeHtml(a.actor || 'the platform') + '</td></tr>';
      });
      h += '</tbody></table></div>';
    }
    h += '</div></div>';
    act.innerHTML = h;
  }
}

// Does this client match the box and the state picker? Search covers the name AND the address,
// because an operator remembers one or the other, and a filter that only matched the visible name
// would answer "no matches" for a row the operator can plainly see.
function cportalMatches(c) {
  const q = String(CPORTAL.query || '').trim().toLowerCase();
  const st = CPORTAL.state || '';
  if (st && c.state !== st) return false;
  if (!q) return true;
  return ((c.name || '') + ' ' + (c.email || '')).toLowerCase().indexOf(q) !== -1;
}

// The table is painted from CPORTAL.data every time, so filtering and the server's own order can
// never disagree — and an action that reloads (invite/resend/revoke) keeps the operator's filter.
function cportalRenderTable() {
  const panel = document.getElementById('cportalPanel');
  if (!panel) return;
  const data = CPORTAL.data || {};
  const clients = (data && Array.isArray(data.clients)) ? data.clients : [];
  if (!clients.length) {
    panel.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--text-secondary);margin:0">' +
      'No contacts with an email address yet. Add a client under Contacts — then their row appears here, ready to invite.</p></div></div>';
    return;
  }
  const shown = clients.filter(cportalMatches);
  const count = document.getElementById('cportalCount');
  if (count) {
    count.textContent = (CPORTAL.query || CPORTAL.state)
      ? ('Showing ' + shown.length + ' of ' + clients.length)
      : (clients.length + (clients.length === 1 ? ' client' : ' clients'));
  }
  if (!shown.length) {
    panel.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--text-secondary);margin:0">' +
      'No client matches that search. Clear the box or choose “Everyone” to see them all.</p></div></div>';
    return;
  }
  let h = '<div class="card"><div class="table-wrap"><table><thead><tr>' +
    '<th>Client</th><th>Portal</th><th>Last sent</th><th>Files</th><th style="text-align:right">Actions</th>' +
    '</tr></thead><tbody>';
  shown.forEach(function (c) {
    const email = String(c.email || '');
    const name = c.name ? escapeHtml(c.name) : escapeHtml(email.split('@')[0]);
    const canResend = c.state === 'expired' || c.state === 'active' || c.state === 'invited';
    // Revoke only where there is something to end: a live link, or a session that may be open.
    // A client never invited has neither, and offering the control would promise an action that
    // does nothing (the API now refuses it in words as well).
    const canRevoke = c.state === 'invited' || c.state === 'active';
    h += '<tr data-client="' + escapeHtmlAttr(email) + '">' +
      '<td><div style="font-weight:600">' + name + '</div>' +
        '<div style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(email) + '</div></td>' +
      '<td>' + cportalStateBadge(c) + '</td>' +
      '<td style="font-size:13px">' + cportalSentLine(c) + '</td>' +
      '<td>' + (c.files ? '<button class="btn btn-ghost btn-xs" onclick="cportalShowFiles(' + JSON.stringify(email).replace(/"/g, '&quot;') + ')">' + c.files + '</button>' : '<span style="color:var(--text-secondary)">0</span>') + '</td>' +
      '<td style="text-align:right;white-space:nowrap">' +
        '<button class="btn btn-primary btn-xs" data-ops="cportal-send-' + escapeHtmlAttr(email) + '" onclick="cportalSend(' + JSON.stringify(email).replace(/"/g, '&quot;') + ', true)">' +
          (canResend ? 'Resend' : 'Invite') + '</button> ' +
        '<button class="btn btn-secondary btn-xs" onclick="cportalSend(' + JSON.stringify(email).replace(/"/g, '&quot;') + ', false)">Copy link</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="cportalShowFiles(' + JSON.stringify(email).replace(/"/g, '&quot;') + ')">Files</button>' +
        (canRevoke ? ' ' + '<button class="btn btn-ghost btn-xs" onclick="cportalRevoke(' + JSON.stringify(email).replace(/"/g, '&quot;') + ')">Revoke</button>' : '') +
      '</td></tr>';
    h += '<tr class="cportal-files-row" style="display:none"><td colspan="5" style="background:var(--surface-2,#f8fafc)"></td></tr>';
  });
  h += '</tbody></table></div></div>';
  panel.innerHTML = h;
}

function cportalApplyFilter() {
  const box = document.getElementById('cportalSearch');
  const pick = document.getElementById('cportalState');
  CPORTAL.query = box ? box.value : '';
  CPORTAL.state = pick ? pick.value : '';
  cportalRenderTable();
}

// What clients have actually filed, and whether uploads can work at all — the one read behind this
// line is GET /api/portal-admin/settings, which existed with no caller. A failure leaves the line
// empty rather than printing a zero it did not measure.
async function cportalLoadStorage() {
  const box = document.getElementById('cportalStorage');
  if (!box) return;
  try {
    const d = await API.get('/portal-admin/settings');
    const files = Number(d && d.files) || 0;
    const bytes = Number(d && d.bytes) || 0;
    const size = bytes >= 1048576 ? (bytes / 1048576).toFixed(1) + ' MB'
      : (bytes ? Math.max(1, Math.round(bytes / 1024)) + ' KB' : '0 KB');
    box.innerHTML = 'Clients have filed <strong>' + files + '</strong> document' + (files === 1 ? '' : 's') +
      ' through the portal (' + size + '). ' +
      (d && d.storage_ready
        ? 'File storage is ready, so uploads work.'
        : 'File storage is not set up on this deployment, so uploads are refused.');
    if (!(d && d.storage_ready)) box.style.color = 'var(--warning)';
  } catch (e) {
    box.textContent = '';
  }
}

async function loadClientPortalTab() {
  const panel = document.getElementById('cportalPanel');
  try {
    const d = await API.get('/portal-admin/clients');
    cportalPaint(d);
  } catch (e) {
    // A workspace without the feature is TOLD so (402 carries the server's sentence); anything else
    // is a real failure and is named as one — the two must not look the same.
    if (panel) {
      panel.innerHTML = '<div class="card"><div class="card-body"><p style="margin:0">' +
        escapeHtml((e && e.message) || 'The clients list could not be loaded.') + '</p></div></div>';
    }
  }
}

function cportalEmailArg(raw) {
  const v = String(raw || '').trim().toLowerCase();
  if (!v || v.indexOf('@') < 0) { cportalSay('Enter the client\'s email address.', true); return null; }
  return v;
}

async function cportalInviteFromForm() {
  const email = cportalEmailArg((document.getElementById('cportalEmail') || {}).value);
  if (!email) return;
  await cportalSend(email, true);
  const box = document.getElementById('cportalEmail');
  if (box) box.value = '';
}

async function cportalCopyFromForm() {
  const email = cportalEmailArg((document.getElementById('cportalEmail') || {}).value);
  if (!email) return;
  await cportalSend(email, false);
}

// ONE call for invite, resend and copy. `send:false` mints the link and hands it back so the
// operator can paste it into their own message — the door exists because a business's mail can be
// down, and because some clients would rather be told in person.
async function cportalSend(email, send) {
  cportalSay(send ? ('Sending to ' + email + '…') : ('Preparing a link for ' + email + '…'), false);
  try {
    const d = await API.post('/portal-admin/invite', { email: email, send: !!send });
    if (d && d.link) {
      await cportalCopyText(d.link);
      cportalSay((d.detail || 'Link ready.') + ' It is on your clipboard — paste it into a message.', false);
    } else {
      cportalSay((d && d.detail) || 'Done.', false);
    }
    await loadClientPortalTab();
  } catch (e) {
    cportalSay((e && e.message) || 'That did not work.', true);
  }
}

async function cportalRevoke(email) {
  const ok = confirmThen('Turn off portal access for ' + email + '?\n\nTheir link stops working and any session they have open ends. Files and projects they filed are kept.');
  if (!ok) return;
  cportalSay('Turning off access for ' + email + '…', false);
  try {
    const d = await API.post('/portal-admin/revoke', { email: email });
    cportalSay((d && d.detail) || 'Access withdrawn.', false);
    await loadClientPortalTab();
  } catch (e) {
    cportalSay((e && e.message) || 'That did not work.', true);
  }
}

// The files a client filed through their portal — GET /api/portal-admin/files, filtered to them.
// Read once per visit and reused, so pressing Files on five rows is one request.
async function cportalShowFiles(email) {
  const allRows = document.querySelectorAll('#cportalPanel tbody tr');
  // The drawer belongs to the row that was pressed: find it by its data-client attribute.
  let drawer = null;
  allRows.forEach(function (tr) { if (tr.getAttribute('data-client') === email) drawer = tr.nextElementSibling; });
  if (!drawer) return;
  if (drawer.style.display !== 'none') { drawer.style.display = 'none'; return; }
  document.querySelectorAll('#cportalPanel tr.cportal-files-row').forEach(function (tr) { tr.style.display = 'none'; });
  drawer.style.display = '';
  const cell = drawer.querySelector('td');
  cell.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading files...</div>';
  try {
    if (!CPORTAL.files) {
      const d = await API.get('/portal-admin/files');
      CPORTAL.files = (d && Array.isArray(d.files)) ? d.files : [];
    }
    const mine = CPORTAL.files.filter(function (f) { return String(f.client_email || '').toLowerCase() === String(email).toLowerCase(); });
    if (!mine.length) {
      cell.innerHTML = '<p style="margin:6px 0;color:var(--text-secondary)">' + escapeHtml(email) + ' has not filed any files through the portal yet.</p>';
      return;
    }
    let h = '<div style="padding:6px 0"><strong style="font-size:13px">Files from ' + escapeHtml(email) + '</strong>' +
      '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;margin-top:6px"><tbody>';
    mine.forEach(function (f) {
      const size = f.size_bytes ? (f.size_bytes > 1048576 ? (f.size_bytes / 1048576).toFixed(1) + ' MB' : Math.max(1, Math.round(f.size_bytes / 1024)) + ' KB') : '';
      h += '<tr><td>' + escapeHtml(f.filename || 'file') + '</td>' +
        '<td style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(size) + '</td>' +
        '<td style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(cportalWhen(f.created_at)) + '</td>' +
        '<td style="text-align:right"><button class="btn btn-secondary btn-xs" onclick="cportalDownload(' + JSON.stringify(f.id).replace(/"/g, '&quot;') + ')">Download</button>' +
        '<button class="btn btn-ghost btn-xs" data-cportal-del="' + escapeHtmlAttr(String(f.id)) + '" data-cportal-name="' + escapeHtmlAttr(String(f.filename || 'this file')) + '" data-cportal-email="' + escapeHtmlAttr(String(email)) + '">Delete</button></td></tr>';
    });
    h += '</tbody></table></div></div>';
    cell.innerHTML = h;
  } catch (e) {
    cell.innerHTML = '<p style="margin:6px 0;color:var(--error)">' + escapeHtml((e && e.message) || 'The files could not be loaded.') + '</p>';
  }
}

// DELETE /api/portal-admin/files/:id — a file a client filed can be removed by the business. The
// list and the download both had controls; the delete arm never did.
async function cportalDeleteFile(id, name, email) {
  // The drawer is repainted from the server, not patched locally: a deleted row that lingers until
  // the next reload is the same lie as a file that was never deleted.
  if (!id) { toast('That file has no id', 'error'); return; }
  if (!confirmThen('Delete "' + name + '" from the client portal? The file is removed for good.')) return;
  try {
    await API.del('/portal-admin/files/' + encodeURIComponent(id));
    toast('File deleted', 'success');
    if (typeof CPORTAL !== 'undefined') CPORTAL.files = [];
    if (email && typeof cportalShowFiles === 'function') cportalShowFiles(email);
  } catch (e) { toast('Could not delete it: ' + ((e && e.message) || e), 'error'); }
}

document.addEventListener('click', function (ev) {
  const t = ev.target && ev.target.closest ? ev.target.closest('[data-cportal-del]') : null;
  if (!t) return;
  ev.preventDefault();
  cportalDeleteFile(t.getAttribute('data-cportal-del'), t.getAttribute('data-cportal-name') || 'this file', t.getAttribute('data-cportal-email') || '');
});

async function cportalDownload(id) {
  try {
    const d = await API.get('/portal-admin/files/' + encodeURIComponent(id) + '/download');
    if (d && d.url) window.open(d.url, '_blank', 'noopener');
  } catch (e) {
    cportalSay((e && e.message) || 'That file could not be opened.', true);
  }
}

// Clipboard first, then a selectable fallback: a link that cannot be copied is useless, and a
// browser that refuses the clipboard API must not leave the operator with nothing. The fallback is
// the console's own dialog with the link in a labelled, pre-selected field (t_9d56667e) — it used
// to be a prompt() box, which some browsers block outright.
async function cportalCopyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (e) {
    cportalShowLink(text);
    return true;
  }
}

function cportalShowLink(text) {
  showModal('Copy this link',
    '<p class="config-desc">Your browser would not copy it automatically. The link is below — it is selected, so press Ctrl+C (or ⌘C) to copy it.</p>' +
    '<div class="form-group"><label for="cportalCopyField">The link</label>' +
    '<input type="text" id="cportalCopyField" readonly value="' + escapeHtmlAttr(String(text || '')) + '"></div>',
    '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
  const el = document.getElementById('cportalCopyField');
  if (el) { el.focus(); if (el.select) el.select(); }
}