/* CoreSwift console module: messages
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */



// ===== THE SETUP DOCUMENTS, OPENED WITH THE SESSION =====
// /guide.html, /onboarding.html and /help.html are no longer public files: the web server closes them and the
// app serves them at /api/docs/<name> to a caller holding a session. A link cannot carry the credential, so
// this fetches the document with it and opens the bytes. Nothing is put in the URL.
// (The `async ` token that stood here — one line, no name, no body, left by commit 038f9a8 when the
// Broadcast tab was inserted — made the browser reject the WHOLE inline console script: MENU and
// TAB_RENDERERS were never defined and the console rendered nothing but the login pane. Removed while
// proving the Tags member count, kanban t_7a54cc6a. csOpenDoc itself is defined below, once.)
// ===== BROADCAST: one message, once, to a list or a tag (David, 2026-11-26) =====
// Not a campaign: a campaign is a sequence with delays and one-contact enrolment. This is "mail this
// audience once, now". The audience is a list or a tag, previewed with real counts before anything is sent,
// and the answer says exactly who was left out and why (no address, opted out, duplicate address).
window.bcLoad = async function () {
  const el = document.getElementById('bcHost');
  if (!el) return;
  try {
    const lists = famList(await API.get('/lists'), 'lists');
    const tags = famList(await API.get('/tags'), 'tags');
    el.innerHTML =
      '<div class="form-group"><label>Who</label>' +
        '<select id="bcKind" onchange="bcKindChanged()">' +
          '<option value="list">A list</option><option value="tag">Everyone with a tag</option>' +
        '</select></div>' +
      '<div class="form-group" id="bcListWrap"><label>List</label><select id="bcList">' +
        lists.map(function (l) { return '<option value="' + escapeHtml(l.id) + '">' + escapeHtml(l.name) + ' (' + (l.member_count || 0) + ')</option>'; }).join('') +
      '</select></div>' +
      '<div class="form-group" id="bcTagWrap" style="display:none"><label>Tag</label><select id="bcTag">' +
        tags.map(function (t) { return '<option value="' + escapeHtml(t.id) + '">' + escapeHtml(t.name) + '</option>'; }).join('') +
      '</select></div>' +
      '<div class="form-group"><label>Subject</label><input id="bcSubject" type="text" placeholder="What the message is about"></div>' +
      '<div class="form-group"><label>Message</label><textarea id="bcBody" rows="8" placeholder="Write it once. Every recipient gets their own copy."></textarea></div>' +
      // THE SIGNATURE, PICKED HERE (kanban t_f88afff0). Blank = the account default. Whatever is
      // chosen is appended as the message is queued, with the Business Profile merge fields filled
      // per recipient, so the block is never typed into the body.
      '<div class="form-group"><label>Signature</label>' +
        '<select id="bcSignature" onchange="bcSigChanged()"><option value="">Account default</option></select>' +
        '<div id="bcSigNote" class="muted" style="font-size:12px;margin-top:4px"></div>' +
        '<iframe id="bcSigPreview" sandbox="" style="display:none;width:100%;height:150px;border:1px solid var(--border,#333);border-radius:8px;background:#fff;margin-top:6px"></iframe>' +
      '</div>' +
      // THE SENDER (kanban t_198daf74): what recipients see as the From. Both empty = the list's own
      // sender when the audience is a list, else the account identity — the server resolves it and
      // reports which one it used under the buttons.
      '<div class="form-group"><label>From name</label>' +
        '<input id="bcFromName" type="text" placeholder="Leave empty for the list or account sender — e.g. David Giraudy, Publisher, Boca Luxe Ledger"></div>' +
      '<div class="form-group"><label>From address</label>' +
        '<input id="bcFromAddr" type="text" placeholder="Leave empty for the list or account sender — e.g. david@yourdomain.com"></div>' +
      '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
        '<button class="btn btn-secondary btn-sm" onclick="bcPreview()">Who would get this?</button>' +
        '<button class="btn btn-primary btn-sm" onclick="bcSend()">Send it now</button>' +
        '<span id="bcResult" class="muted" style="font-size:13px"></span></div>' +
      '<p class="muted" style="font-size:12px;margin-top:10px">A broadcast is queued for the mail pass, which applies your ' +
        'footer, the one-click opt-out and the suppression list. Anyone who asked this account to stop mailing is ' +
        'reported as skipped, never as sent.</p>';
    bcLoadSignatures();
  } catch (e) { el.innerHTML = '<p class="muted">Could not load audiences: ' + escapeHtml(e.message) + '</p>'; }
};

// The signature library, offered in the composer. A failure here never blocks the send: the
// account default is what the backend applies when nothing is chosen.
window.bcLoadSignatures = async function () {
  const sel = document.getElementById('bcSignature');
  if (!sel) return;
  try {
    const d = await API.get('/signatures');
    const rows = (d && d.signatures) || [];
    sel.innerHTML = '<option value="">Account default</option>' + rows.map(function (s) {
      return '<option value="' + escapeHtmlAttr(s.id) + '">' + escapeHtml(s.name) + (s.is_default ? ' (default)' : '') + '</option>';
    }).join('');
    const note = document.getElementById('bcSigNote');
    if (note) {
      note.textContent = d && d.default_id
        ? 'The default is added to every message unless you pick another above.'
        : 'No signature is set yet — add one on the Signatures screen.';
    }
  } catch (e) { /* leave the single "Account default" option */ }
};

window.bcSigChanged = async function () {
  const sel = document.getElementById('bcSignature');
  const frame = document.getElementById('bcSigPreview');
  const note = document.getElementById('bcSigNote');
  if (!sel || !frame) return;
  const id = sel.value;
  if (!id) {
    frame.style.display = 'none';
    if (note) note.textContent = '';
    return;
  }
  try {
    const d = await API.post('/signatures/preview', { id: id });
    frame.srcdoc = '<!doctype html><html><head><meta charset="utf-8"></head><body style="margin:12px;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif">' +
      (d.html || '<p style="color:#6b7280;font:13px system-ui">This signature has nothing to print.</p>') + '</body></html>';
    frame.style.display = '';
    if (note) note.textContent = (d.unresolved && d.unresolved.length)
      ? 'Merge fields with no value yet: ' + d.unresolved.join(', ')
      : 'This is the block that will be added to every copy.';
  } catch (e) { frame.style.display = 'none'; }
};

window.bcKindChanged = function () {
  const kind = (document.getElementById('bcKind') || {}).value;
  const lw = document.getElementById('bcListWrap'), tw = document.getElementById('bcTagWrap');
  if (lw) lw.style.display = kind === 'list' ? '' : 'none';
  if (tw) tw.style.display = kind === 'tag' ? '' : 'none';
};

function bcAudience() {
  const kind = (document.getElementById('bcKind') || {}).value;
  const sig = ((document.getElementById('bcSignature') || {}).value || '').trim();
  const base = kind === 'tag'
    ? { tag_id: (document.getElementById('bcTag') || {}).value }
    : { list_id: (document.getElementById('bcList') || {}).value };
  // '' means "let the backend resolve the account default" — never send an empty id.
  if (sig) base.signature_id = sig;
  const fromName = ((document.getElementById('bcFromName') || {}).value || '').trim();
  const fromAddr = ((document.getElementById('bcFromAddr') || {}).value || '').trim();
  // Empty = let the server inherit the list's own sender, then the account identity.
  if (fromName) base.from_name = fromName;
  if (fromAddr) base.from_address = fromAddr;
  return base;
}

// The resolved From identity in one sentence (kanban t_198daf74), so the operator sees the sender
// the server will actually use before pressing send.
function bcSenderLine(sd) {
  if (!sd) return '';
  const who = sd.from_address
    ? (sd.from_name ? sd.from_name + ' <' + sd.from_address + '>' : sd.from_address)
    : null;
  const src = sd.source === 'list' ? ' (the list\'s own sender)'
    : sd.source === 'request' ? ' (set here)' : '';
  return who ? ' Sending as ' + who + src + '.' : ' Sending as the account identity.';
}

window.bcPreview = async function () {
  const out = document.getElementById('bcResult');
  try {
    const d = await API.post('/broadcasts/preview', Object.assign(bcAudience(), {
      subject: (document.getElementById('bcSubject') || {}).value || 'preview',
      body: (document.getElementById('bcBody') || {}).value || 'preview'
    }));
    out.textContent = 'Would send to ' + d.would_send + '. Left out: ' + d.no_address + ' with no address, '
      + d.suppressed + ' opted out, ' + d.duplicate_addresses + ' duplicate address(es).' + bcSenderLine(d.sender);
  } catch (e) { out.textContent = 'Could not check: ' + e.message; }
};

window.bcSend = async function () {
  const out = document.getElementById('bcResult');
  const subject = (document.getElementById('bcSubject') || {}).value || '';
  const body = (document.getElementById('bcBody') || {}).value || '';
  if (!subject.trim() || !body.trim()) { toast('Add a subject and a message first.', 'error'); return; }
  const who = await API.post('/broadcasts/preview', Object.assign(bcAudience(), { subject: subject, body: body })).catch(function () { return null; });
  if (!who) { toast('Could not check the audience.', 'error'); return; }
  if (!confirmThen('Send this once to ' + who.would_send + ' ' + (who.would_send === 1 ? 'person' : 'people') + '?\n\n'
    + who.no_address + ' have no address, ' + who.suppressed + ' have opted out — they will not be mailed.')) return;
  try {
    const r = await API.post('/broadcasts', Object.assign(bcAudience(), { subject: subject, body: body, send: true }));
    out.textContent = 'Queued ' + r.queued + '. Left out: ' + r.no_address + ' no address, ' + r.suppressed + ' opted out.' + bcSenderLine(r.sender);
    toast('Queued ' + r.queued + ' message(s).', 'success');
  } catch (e) { out.textContent = 'Could not send: ' + e.message; toast('Could not send: ' + e.message, 'error'); }
};
function showComposeModal(){ showModal('Compose Message', '<div class="form-group"><label>To (contact)</label><select id="composeContact"><option value="">Select a contact&#8230;</option></select></div><div class="form-group"><label>Subject</label><input type="text" id="composeSubject"></div><div class="form-group"><label>Message</label><textarea rows="5" id="composeBody"></textarea></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="composeSend" onclick="submitCompose()">Send</button>'); loadComposeContacts(); }
// Populate the recipient select from the tenant's own contacts (GET /api/contacts -> {contacts:[...]}).
async function loadComposeContacts(){
  const sel=document.getElementById('composeContact');
  if(!sel) return;
  try {
    const contacts=famList(await API.get('/contacts'), 'contacts');
    if (Array.isArray(contacts)) contacts.slice(0,200).forEach(c=>{
      const o=document.createElement('option');
      o.value=c.id||'';
      o.textContent=(c.name||c.full_name||c.email||'contact')+(c.email?' <'+c.email+'>':'');
      sel.appendChild(o);
    });
  } catch(e){ /* leave the placeholder option; the send path still records the message */ }
}
// Wired to the real backend (POST /api/messages -> src/messages/handlers.rs::create). This control used
// to close the modal and toast "Message sent" with NO request, so the operator was told a message went
// out while cs_messages held nothing. The route records an OUTBOUND message in the unified inbox with
// channel 'manual' / status 'new' — it does not deliver anything — so the toast now says "saved to the
// inbox" instead of "sent". Body: {contact_id (optional), sender_name (required, the logged-in user),
// sender_email, subject, body (required)}; POST answers 201 with {message:{...}}. The list refreshes
// from TAB_LOADERS['messages'].
async function submitCompose(){
  const contact_id=((document.getElementById('composeContact')||{}).value||'');
  const subject=((document.getElementById('composeSubject')||{}).value||'').trim();
  const body=((document.getElementById('composeBody')||{}).value||'').trim();
  const user=(typeof STATE!=='undefined'&&STATE&&STATE.user)?STATE.user:null;
  const sender_name=(user&&(user.name||user.email))||'operator';
  const sender_email=(user&&user.email)||null;
  if(!body){ toast('A message body is required','error'); return; }
  const btn=document.getElementById('composeSend');
  if(btn){ btn.disabled=true; btn.textContent='Sending...'; }
  try {
    await API.post('/messages', { contact_id: contact_id||null, sender_name: sender_name, sender_email: sender_email, subject: subject||null, body: body });
    closeModal();
    toast('Message saved to the inbox','success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['messages']) TAB_LOADERS['messages']();
  } catch(e){
    toast('Could not save message: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Send'; }
  }
}
// Live inbox list. GET /api/messages answers {"messages":[...],"page":..,"per_page":..,"total":..}
// (src/messages/handlers.rs::list).
async function loadMessagesTab(){
  const el=document.getElementById('messagesList');
  if(!el) return;
  try {
    const r=await API.get('/messages');
    const arr=(r&&Array.isArray(r.messages))?r.messages:[];
    let rows=arr.map(m=>{
      const sub=escapeHtml(String(m.subject||'(no subject)'));
      const st=escapeHtml(String(m.status||''));
      const d=escapeHtml(String(m.created_at||'').replace('T',' ').slice(0,16));
      // The row opens the message and offers the delete: GET/DELETE /api/messages/:id existed with
      // no control, so a message could be composed, listed, and never read in full or removed.
      const mid=escapeHtmlAttr(String(m.id||''));
      return '<div class="config-item"><div class="config-info"><div class="config-label">'+sub+'</div><div class="config-desc">'+(d||'')+(st?' \u00b7 '+st:'')+'</div></div>'+
        '<div style="white-space:nowrap"><button type="button" class="btn btn-ghost btn-xs" data-msg-view="'+mid+'">Open</button>'+
        '<button type="button" class="btn btn-ghost btn-xs" data-msg-del="'+mid+'">Delete</button></div></div>';
    });
    el.innerHTML=rows.length?('<div class="config-list">'+rows.join('')+'</div>'):'<p style="color:var(--text-secondary)">No messages yet. Use &ldquo;Compose&rdquo;.</p>';
  } catch(e){
    el.innerHTML='<p style="color:var(--text-secondary)">Messages unavailable: '+escapeHtml(String(e.message||e))+'</p>';
  }
}
// ── MESSAGES: open + delete (2026-12-02) ─────────────────────────────────────────────
// GET/PUT/DELETE /api/messages/:id shipped with no control; the list rendered a subject and a
// date and stopped there. A unified inbox whose messages cannot be opened is a log, not an inbox.
async function msgOpen(id){
  if(!id){ toast('That message has no id','error'); return; }
  let m=null;
  try { m=await API.get('/messages/'+encodeURIComponent(id)); }
  catch(e){ toast('Could not open the message: '+((e&&e.message)||e),'error'); return; }
  const row=(m&&m.message)?m.message:m;
  if(!row){ toast('That message is gone','error'); return; }
  showModal(escapeHtml(String(row.subject||'(no subject)')),
    '<div class="form-group"><label>From</label><div>'+escapeHtml(String(row.sender_name||''))+(row.sender_email?' &lt;'+escapeHtml(String(row.sender_email))+'&gt;':'')+'</div></div>'+
    '<div class="form-group"><label>When</label><div>'+escapeHtml(String(row.created_at||'').replace('T',' ').slice(0,16))+(row.status?' \u00b7 '+escapeHtml(String(row.status)):'')+'</div></div>'+
    '<div class="form-group"><label>Message</label><pre style="white-space:pre-wrap;max-height:340px;overflow:auto;margin:0">'+escapeHtml(String(row.body||''))+'</pre></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>'+
    '<button class="btn btn-danger" data-msg-del="'+escapeHtmlAttr(String(row.id||id))+'">Delete</button>');
}
async function msgDelete(id){
  if(!id){ toast('That message has no id','error'); return; }
  if(!confirmThen('Delete this message from the inbox? The row is removed for good.')) return;
  try {
    await API.del('/messages/'+encodeURIComponent(id));
    closeModal(); toast('Message deleted','success');
    if(typeof TAB_LOADERS!=='undefined'&&TAB_LOADERS['messages']) TAB_LOADERS['messages']();
  } catch(e){ toast('Could not delete it: '+((e&&e.message)||e),'error'); }
}
document.addEventListener('click',function(ev){
  const t=ev.target; if(!t||!t.closest) return;
  const v=t.closest('[data-msg-view]');
  if(v){ ev.preventDefault(); msgOpen(v.getAttribute('data-msg-view')); return; }
  const d=t.closest('[data-msg-del]');
  if(d){ ev.preventDefault(); msgDelete(d.getAttribute('data-msg-del')); return; }
});

// A ticket's own status vocabulary, in the words a person uses. The VALUES are the table's
// (`tickets_status_check`: new, open, pending, on_hold, solved, closed); the LABELS are plain
// English, so `pending` reads as "In progress" here exactly as it does on the dashboard tile.
const TICKET_STATUSES = ['new', 'open', 'pending', 'on_hold', 'solved', 'closed'];
const TICKET_STATUS_LABELS = { new: 'New', open: 'Open', pending: 'In progress', on_hold: 'On hold', solved: 'Solved', closed: 'Closed' };
function ticketStatusLabel(v) { return TICKET_STATUS_LABELS[v] || v; }
// Move this ticket through its own lifecycle from the console. The SERVER validates the word (a
// wrong one answers 400 and names the six), so a stale page can never write a status the table does
// not allow. Solved and closed are the two states that also queue the ticket for the knowledge base.
async function setTicketStatus(id, status, children) {
  const sel = document.getElementById('tkStatusSel');
  if (!sel && !status) return;
  const next = status || sel.value;
  try {
    await API.call('PATCH', '/tickets/' + id, children ? { status: next, children: children } : { status: next });
    closeModal();
    toast('Ticket moved to ' + ticketStatusLabel(next), 'success');
    switchTab('tickets');
  } catch (e) {
    // Open child tickets: the server asks what to do with them (audit gap 2.12).
    if (!children && tkChildrenAsk(e, function (c) { setTicketStatus(id, next, c); })) return;
    toast('Could not change the status: ' + ((e && e.message) || 'unknown error'), 'error');
  }
}
async function openTicket(id) {
  try {
    const data = await API.get('/tickets/' + id);
    const t = (data && data.ticket) || {};
    const msgs = (data && data.messages) || [];
    let ticketAttachments = [];
    try {
      const att = await API.get('/helpdesk/tickets/' + id + '/attachments');
      ticketAttachments = (att && att.attachments) || [];
    } catch (e) { ticketAttachments = []; }
    const assignee = data && data.assigned_member;
    let html = '<div id="tkPresence"></div><div class="card"><div class="card-body">' +
      '<p style="margin-bottom:8px"><strong>' +
        (t.number ? '<code style="margin-right:8px">#' + escapeHtml(String(t.number)) + '</code>' : '') +
        escapeHtml(t.subject || 'Ticket') + '</strong></p>' +
      '<p style="color:var(--text-secondary);white-space:pre-wrap">' + escapeHtml(t.description || '') + '</p>' +
      '<p style="color:var(--text-muted);font-size:12px">Status: ' + escapeHtml(t.status || 'open') +
      ' · Priority: ' + escapeHtml(t.priority || 'medium') + ' · Source: ' + escapeHtml(t.source || 'form') +
      // The same person the shared inbox shows for this thread (kanban t_5f314e9a). Assignment is
      // made in the Inbox — one object, two views — so this line reports it instead of inventing a
      // second, ticket-only owner that the inbox would never show.
      ' · Assigned to: <strong>' + escapeHtml((assignee && (assignee.name || assignee.email)) || 'nobody yet') + '</strong>' +
      (assignee ? ' <span style="opacity:.7">(set in the shared inbox)</span>' : ' <span style="opacity:.7">(assign it from the shared inbox)</span>') + '</p>' +
      // CS-22: what the customer needs in order to see this request in the 💬 My Support portal —
      // their address plus a reference. The ticket id is already on screen; nothing is hardcoded.
      '<p style="color:var(--text-muted);font-size:12px">Client portal reference: <code>' +
        escapeHtml(String(t.id || id).slice(0, 8)) + '</code> — the client opens My Support and signs in with their email address and this reference.</p>' +
      // WHERE THE WORK IS. The status line above is this desk's own record and until now nothing in
      // the console could change it, so a ticket could only be moved by an agent or the API. The
      // options are the table's six values; the labels are the words a person uses for them.
      '<div style="display:flex;gap:8px;align-items:center;margin-top:10px;flex-wrap:wrap">' +
        '<label for="tkStatusSel" style="font-size:12px;color:var(--text-muted)">Change status</label>' +
        '<select id="tkStatusSel" style="padding:6px 8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary);font-size:13px">' +
          TICKET_STATUSES.map(v => '<option value="' + v + '"' + ((t.status || 'open') === v ? ' selected' : '') + '>' + ticketStatusLabel(v) + '</option>').join('') +
        '</select>' +
        '<button class="btn btn-primary btn-sm" onclick="setTicketStatus(\'' + id + '\')">Save status</button>' +
      '</div><div id="tkScenarios"></div>' +
      '</div></div><div id="tkTeam" style="margin-top:12px"></div>';
    html += '<div id="tkHistory" style="margin-top:12px"></div>';
    html += '<div class="card" style="margin-top:12px"><div class="card-header">Thread</div><div class="card-body">';
    if (!msgs.length) {
      html += '<p style="color:var(--text-secondary)">No replies yet.</p>';
    } else {
      // which files arrived with which message
      const ATT = {};
      (ticketAttachments || []).forEach(a => {
        (ATT[a.ticket_message_id] = ATT[a.ticket_message_id] || []).push(a);
      });
      msgs.forEach(m => {
        // A note is the team talking to itself: amber bar, labelled, and marked as never sent. A reply
        // is what the customer received. Rendering the two identically is how somebody eventually sends
        // the wrong one.
        const isNote = (m.kind || 'reply') === 'note';
        const accent = isNote ? '#d97706' : 'var(--border)';
        const who = isNote ? 'internal note · never sent to the client'
                           : escapeHtml(m.sender_type || '') + ' · reply sent';
        html += '<div style="border-left:3px solid ' + accent + ';padding:6px 10px;margin-bottom:8px' +
          (isNote ? ';background:rgba(217,119,6,.08);border-radius:0 6px 6px 0' : '') + '">' +
          '<div style="font-size:12px;color:' + (isNote ? '#b45309' : 'var(--text-muted)') + '">' +
          who + ' · ' + escapeHtml(m.created_at ? new Date(m.created_at).toLocaleString() : '') + '</div>' +
          '<div style="white-space:pre-wrap">' + escapeHtml(m.message || '') + '</div>' +
          // Only a reply can become its own ticket: a note and a system event are this ticket's history.
          ((m.kind || 'reply') === 'reply' && m.id
            ? '<button class="btn btn-ghost btn-xs" style="margin-top:4px" ' +
              'onclick="splitTicket(\'' + id + '\', \'' + escapeHtml(String(m.id)) + '\')">Split out</button>'
            : '') +
          // The files the customer sent are part of what they said.
          ((ATT[m.id] || []).map(a =>
            '<div style="margin-top:6px"><a href="#" onclick="event.preventDefault();downloadAttachment(' +
              JSON.stringify(a.message_row_id).replace(/"/g, '&quot;') + ',' +
              JSON.stringify(a.attachment_id).replace(/"/g, '&quot;') + ',' +
              JSON.stringify(a.filename).replace(/"/g, '&quot;') + ')" ' +
              'style="font-size:12px">📎 ' + escapeHtml(a.filename) +
              (a.size_bytes ? ' <span style="color:var(--text-muted)">(' +
                 Math.round(a.size_bytes / 1024) + ' KB)</span>' : '') + '</a></div>').join('')) +
          '</div>';
      });
    }
    html += '<div class="form-group"><label>Write to the client, or leave a note only your team sees</label>' +
      ((CR.replies && CR.replies.length)
        ? '<select style="margin-bottom:6px" onchange="if(this.value){insertCanned(this.value, \'' + id + '\');this.value=\'\'}">' +
          '<option value="">Insert a saved answer…</option>' +
          CR.replies.map(r => '<option value="' + escapeHtml(String(r.id)) + '">' + escapeHtml(r.title) +
            (r.shortcut ? ' (/' + escapeHtml(r.shortcut) + ')' : '') + '</option>').join('') +
          '</select>'
        : '') +
      '<textarea rows="3" id="tkReplyBox"></textarea></div>';
    html += '</div></div>';
    loadTicketHistory(id, (t.contact_email || ''), t.contact_id || null);
    showModal('🎫 ' + escapeHtml(t.subject || 'Ticket'), html,
      '<button class="btn btn-ghost" onclick="deleteTicket(\'' + id + '\')" style="color:#dc2626;margin-right:auto">Delete…</button>' +
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
      '<button class="btn btn-ghost" onclick="mergeTicket(\'' + id + '\')">Merge into…</button>' +
      '<button class="btn btn-secondary" onclick="replyTicket(\'' + id + '\', true)">Add internal note</button>' +
      '<button class="btn btn-primary" onclick="replyTicket(\'' + id + '\')">Send reply</button>', true);
    ticketTeamMount(id, data);
  } catch (e) {
    toast('Could not open the ticket: ' + e.message, 'error');
  }
}
// ── What this customer has sent before (David, 2026-11-14) ──────────────────────────────────────
// The single most useful thing an agent can know: is this a new person or the fifth time this month. The
// history is read from the account's own queue, narrowed to this address, so it can never be another
// customer's — the server applies the account scope, this only asks the question.
async function loadTicketHistory(currentId, email, contactId) {
  const el = document.getElementById('tkHistory');
  if (!el) return;
  if (!email && !contactId) return;
  const q = email
    ? 'contact_email=' + encodeURIComponent(email)
    : 'contact_id=' + encodeURIComponent(contactId);
  try {
    const d = await API.get('/tickets?view=all&limit=50&' + q);
    const all = ((d && d.tickets) || []).filter(x => String(x.id) !== String(currentId));
    if (!all.length) return;
    const open = all.filter(x => ['new', 'open', 'pending', 'on_hold'].includes(x.status)).length;
    const rows = all.slice(0, 5).map(x =>
      '<div style="display:flex;gap:8px;align-items:baseline;padding:4px 0;border-bottom:1px solid var(--border)">' +
        '<span style="font-size:12px;color:var(--text-muted);min-width:64px">' +
          (x.number ? '#' + escapeHtml(String(x.number)) : '—') + '</span>' +
        '<a href="#" style="flex:1;font-size:13px" onclick="event.preventDefault();closeModal();openTicket(\'' +
          escapeHtml(String(x.id)) + '\')">' + escapeHtml(x.subject || '') + '</a>' +
        '<span class="badge ' + (['solved', 'closed'].includes(x.status) ? 'badge-success' : 'badge-warning') + '">' +
          escapeHtml(x.status) + '</span>' +
      '</div>').join('');
    el.innerHTML = '<div class="card"><div class="card-body">' +
      '<div style="font-size:13px;margin-bottom:6px"><strong>' + all.length + '</strong> earlier ticket(s) from this client' +
        (open ? ' — <span style="color:#b45309">' + open + ' still open</span>' : '') + '</div>' +
      rows + '</div></div>';
  } catch (e) {
    el.innerHTML = '';
  }
}

// ── Attachments (David, 2026-11-14) ──────────────────────────────────────────────────────────────
// The file is fetched with the session token and handed to the browser as a blob: a plain link would be an
// anonymous request, and the download route refuses those.
async function downloadAttachment(messageRowId, attachmentId, filename) {
  try {
    const res = await fetch('/api/private-email/messages/' + messageRowId + '/attachments/' + attachmentId, {
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (!res.ok) { toast('Could not fetch that file (' + res.status + ')', 'error'); return; }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url; a.download = filename || 'attachment';
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 5000);
  } catch (e) { toast(e.message, 'error'); }
}

// Insert a saved answer into the reply box, already filled for THIS ticket.
async function insertCanned(id, ticketId) {
  try {
    const d = await API.post('/helpdesk/canned/' + id + '/render', { ticket_id: ticketId });
    const box = document.getElementById('tkReplyBox');
    if (!box) return;
    box.value = (box.value ? box.value + '\n\n' : '') + (d.text || '');
    box.focus();
  } catch (e) { toast(e.message, 'error'); }
}

// ── Merge and split (David, 2026-11-14) ─────────────────────────────────────────────────────────
// Two tickets that are really one conversation, and one ticket that is really two. The customer's words
// exist once at every moment: both operations MOVE messages inside a transaction, they never copy them.
// The merge target is named in the console's own dialog (t_9d56667e) — a labelled number field with
// the consequence written beside it — instead of a prompt() box.
function mergeTicket(id) {
  showModal('Merge this ticket into another',
    '<p class="config-desc">The other ticket keeps its number; this one closes and points at it. Its messages move across — they are never copied.</p>' +
    '<div class="form-group"><label for="tkMergeInto">Ticket number to merge into</label>' +
    '<input type="text" id="tkMergeInto" inputmode="numeric" autocomplete="off" placeholder="e.g. 1042"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="mergeTicketInto(\'' + escapeHtmlAttr(String(id)) + '\')">Merge ticket</button>');
  const el = document.getElementById('tkMergeInto');
  if (el) el.focus();
}

async function mergeTicketInto(id) {
  const el = document.getElementById('tkMergeInto');
  const entered = (((el && el.value) || '')).replace('#', '').trim();
  if (!entered) { toast('Type the number of the ticket to merge into.', 'error'); if (el) el.focus(); return; }
  if (!/^[0-9]+$/.test(entered)) { toast('That is not a ticket number — type digits only.', 'error'); if (el) el.focus(); return; }
  try {
    // the number is resolved against the account's own queue — never a free-typed id
    const d = await API.get('/tickets?view=all&limit=100');
    const all = (d && d.tickets) || [];
    const target = all.find(t => String(t.number) === String(entered));
    if (!target) { toast('No ticket #' + entered + ' in this account', 'error'); return; }
    if (String(target.id) === String(id)) { toast('A ticket cannot be merged into itself', 'error'); return; }
    const res = await API.post('/tickets/' + id + '/merge', { into: target.id });
    closeModal();
    toast('Merged into #' + res.survivor_number + ' — ' + res.messages_moved + ' message(s) moved', 'success');
    openTicket(target.id);
  } catch (e) { toast(e.message, 'error'); }
}

function splitTicket(id, messageId) {
  showModal('Move this message into its own ticket',
    '<p class="config-desc">It leaves this conversation and becomes a ticket of its own.</p>' +
    '<label style="display:flex;gap:10px;align-items:center"><input type="checkbox" id="tkSplitChild" style="width:auto"> Keep it under this ticket as a child</label>',
    '<button class="btn btn-ghost" onclick="openTicket(\'' + id + '\')">Cancel</button>' +
    '<button class="btn btn-primary" onclick="splitTicketGo(\'' + id + '\',\'' + messageId + '\')">Split out</button>');
}
async function splitTicketGo(id, messageId) {
  try {
    const res = await API.post('/tickets/' + id + '/split', { message_id: messageId, as_child: document.getElementById('tkSplitChild').checked });
    toast('Split into #' + res.number, 'success');
    closeModal();
    openTicket(id);
  } catch (e) { toast(e.message, 'error'); }
}

async function replyTicket(id, isNote, anyway) {
  const el = document.getElementById('tkReplyBox');
  const message = el ? el.value.trim() : '';
  if (!message) { toast(isNote ? 'Write the note first' : 'Write a reply first', 'error'); return; }
  try {
    // CS-22: a reply written in the tenant console is the STAFF side of the thread. It used to be
    // stored as sender_type 'contact', which made the agent's own answer read as the customer's —
    // wrong in this console and wrong in the customer portal, where 'contact' renders as "you".
    // The server decides what is emailed, from `kind`: a note is never sent anywhere.
    await API.post('/tickets/' + id + '/messages',
      { message: message, sender_type: 'agent', kind: isNote ? 'note' : 'reply', check_collision: !isNote && !anyway });
    toast(isNote ? 'Note saved — only your team can see it' : 'Reply sent', 'success');
    openTicket(id);
  } catch (e) {
    const go = csSendAnyway(e);   // somebody else is mid-reply: ask first (audit gap 2.11)
    if (go !== null) { if (go) replyTicket(id, isNote, true); return; }
    toast((isNote ? 'Note failed: ' : 'Reply failed: ') + e.message, 'error'); }
}

// ===== NOTIFICATIONS =====
// Drives GET /api/notifications (feed), GET /api/notifications/unread-count (header bell),
// POST /api/notifications/read-all and POST /api/notifications/:id/read.
var notifPollTimer = null;

async function loadNotifCount() {
  if (!STATE.token) return;
  try {
    const d = await API.get('/notifications/unread-count');
    const n = (d && d.unread_count) || 0;
    const b = document.getElementById('notifBadge');
    if (!b) return;
    b.textContent = n > 99 ? '99+' : String(n);
    b.style.display = n > 0 ? 'inline-block' : 'none';
  } catch (_) { /* badge is decoration; never surface a poll failure as a toast */ }
}

function startNotifPoll() {
  stopNotifPoll();
  notifPollTimer = setInterval(loadNotifCount, 60000);
}

function stopNotifPoll() {
  if (notifPollTimer) { clearInterval(notifPollTimer); notifPollTimer = null; }
}

async function loadNotifications() {
  const el = document.getElementById('notifList');
  if (!el) return;
  try {
    const d = await API.get('/notifications?per_page=50');
    const items = (d && d.notifications) || [];
    if (!items.length) {
      el.innerHTML = card('Inbox', '<div class="empty-state"><div class="empty-icon">🔔</div><h3>No notifications</h3><p>You are all caught up.</p></div>');
    } else {
      let h = '<div class="card"><div class="card-body"><div class="config-list">';
      items.forEach(function (n) {
        const unread = (n.read === false);
        const title = n.title || n.message || '(notification)';
        const body = (n.title && n.message) ? n.message : '';
        // WHAT THE NOTICE IS ABOUT. A support notice carries its ticket in `metadata`
        // ({ticket_id, ticket_number}); before this the row said "open ticket #12" and offered no
        // way to do it, so the reader had to leave the feed and hunt the ticket by number.
        const meta = (n.metadata && typeof n.metadata === 'object') ? n.metadata : {};
        const noticeTicketId = meta.ticket_id ? String(meta.ticket_id) : '';
        const noticeTicketNo = meta.ticket_number ? String(meta.ticket_number) : '';
        const openBtn = noticeTicketId
          ? '<button class="btn btn-ghost btn-xs" data-notice-ticket="' + escapeHtml(noticeTicketId) + '" ' +
            'onclick="event.stopPropagation();openTicketFromNotice(\'' + escapeHtml(String(n.id)) + '\',\'' + escapeHtml(noticeTicketId) + '\')">' +
            'Open ticket' + (noticeTicketNo ? ' #' + escapeHtml(noticeTicketNo) : '') + '</button> '
          : '';
        h += '<div class="config-item"' + (unread ? ' style="cursor:pointer" onclick="markNotificationRead(\'' + n.id + '\')"' : '') + '>' +
          '<div class="config-info">' +
            '<div class="config-label">' + escapeHtml(title) +
              (unread ? ' <span class="badge badge-primary">new</span>' : '') + '</div>' +
            (body ? '<div class="config-desc">' + escapeHtml(body) + '</div>' : '') +
            (n.created_at ? '<div class="config-desc">' + new Date(n.created_at).toLocaleString() + '</div>' : '') +
          '</div>' +
          '<div style="display:flex;gap:8px;align-items:center">' + openBtn +
            (unread ? '<span class="config-desc">Mark read</span>' : '<span class="badge badge-muted">read</span>') +
          '</div>' +
        '</div>';
      });
      h += '</div></div></div>';
      el.innerHTML = h;
    }
  } catch (e) {
    el.innerHTML = card('Inbox', '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed('your notifications')) + '</p>');
  }
  loadNotifCount();
}

// A notice that names an object opens it. Marks the notice read (the badge drops) and then opens
// the ticket exactly as the Tickets screen does, so the feed is a way INTO the work, not a list of
// sentences about it.
async function openTicketFromNotice(notificationId, ticketId) {
  try { await API.post('/notifications/' + encodeURIComponent(notificationId) + '/read'); } catch (e) {}
  if (STATE.activeTab === 'notifications') loadNotifications(); else loadNotifCount();
  await openTicket(ticketId);
}

async function markNotificationRead(id) {
  try {
    await API.post('/notifications/' + id + '/read');
  } catch (e) { toast(e.message, 'error'); }
  if (STATE.activeTab === 'notifications') loadNotifications(); else loadNotifCount();
}

async function markAllNotificationsRead() {
  try {
    const r = await API.post('/notifications/read-all');
    toast((r && r.message) || 'All marked as read', 'success');
  } catch (e) { toast(e.message, 'error'); }
  if (STATE.activeTab === 'notifications') loadNotifications(); else loadNotifCount();
}

// ── THE MAIL GATE (David, 2026-11-20) ─────────────────────────────────────────────────────────────
// "Once they try to go to a feature that requires any of them, that gate will stop them from breaking
// anything on their end or assuming the system doesn't work."
//
// A feature that needs mail asks this first. If the lane is not ready the feature is REPLACED by the
// setup it needs — not a dead button and not a silent no-op. The answer comes from the server
// (`/private-email/readiness`), so the gate cannot disagree with what the send path will do.
let MAIL_READY = null;

async function loadMailReadiness(force) {
  if (MAIL_READY && !force) return MAIL_READY;
  try { MAIL_READY = await API.get('/private-email/readiness'); }
  catch (e) { MAIL_READY = null; }
  return MAIL_READY;
}

function mailLane(ready, lane) {
  const lanes = (ready && ready.lanes) || [];
  return lanes.filter(function (l) { return l.lane === lane; })[0] || null;
}

// Returns the blocking screen, or null when the lane is ready. `what` names the feature so the words
// belong to the page the person actually opened.
// A lane that is missing but does not have to stop the whole page: say what will not work, on the page
// where it will not work, with the fix one click away. Used by pages that are useful without mail
// (rules that tag or score, tickets that still queue) but send mail as part of their job.
function mailLaneBanner(ready, lane, effect) {
  const l = mailLane(ready, lane);
  if (!l || l.ready) return '';
  return '<div class="card" style="border-left:3px solid #f59e0b;margin-bottom:12px">' +
    '<strong>' + escapeHtml(effect) + '</strong>' +
    '<div style="margin-top:6px;font-size:13px">' + escapeHtml(l.reason || '') + '</div>' +
    (l.action ? '<div style="margin-top:6px;font-size:12.5px;opacity:.85">' + escapeHtml(l.action) + '</div>' : '') +
    '<div style="margin-top:10px"><button class="btn btn-primary btn-xs" onclick="switchTab(\'inbox\')">Set up email</button></div>' +
    '</div>';
}

// ── NOTIFICATION RULES (2026-11-21) ──────────────────────────────────────────────────────────────
// The page above drives the feed. The RULES that decide what lands in it (and the outbox the engine
// drains) had no screen: GET/POST /api/notifications/rules, PATCH/DELETE /:id, GET /api/notifications/queue.
var NTR = { rules: [] };

async function ntLoadRules() {
  const el = document.getElementById('ntRulesWrap');
  if (!el) return;
  let rules = [], queue = [];
  try { const d = await API.get('/notifications/rules'); rules = (d && Array.isArray(d.rules)) ? d.rules : []; } catch (_) {}
  try { const q = await API.get('/notifications/queue'); queue = (q && Array.isArray(q.items)) ? q.items : []; } catch (_) {}
  NTR.rules = rules;
  const ruleRows = rules.map(function (r) {
    return [
      '<strong>' + escapeHtml(r.trigger_event || '—') + '</strong>',
      escapeHtml(r.action || '—'),
      escapeHtml(r.target_entity || '—'),
      r.is_active === false ? '<span class="badge badge-muted">paused</span>' : '<span class="badge badge-success">live</span>',
      '<button type="button" class="btn btn-ghost btn-xs" data-ntr-toggle="' + escapeHtmlAttr(String(r.id)) + '" data-ntr-active="' + (r.is_active === false ? '0' : '1') + '">' + (r.is_active === false ? 'Switch on' : 'Pause') + '</button> ' +
      '<button type="button" class="btn btn-ghost btn-xs" data-ntr-del="' + escapeHtmlAttr(String(r.id)) + '">Remove</button>'
    ];
  });
  const qRows = queue.slice(0, 10).map(function (i) {
    return [escapeHtml(i.title || i.trigger_event || i.kind || '—'), escapeHtml(String(i.created_at || '').slice(0, 16).replace('T', ' ')), escapeHtml(i.status || (i.sent ? 'sent' : 'waiting'))];
  });
  const body =
    '<p style="color:var(--text-secondary);margin:0 0 10px">What CoreSwift does on your behalf when something happens — a deal goes quiet, a form is filled in, a booking lands. These are the rules behind the alerts in the list above.</p>' +
    '<div style="margin-bottom:10px"><button type="button" class="btn btn-primary btn-sm" data-ntr-add="1">+ New rule</button></div>' +
    (rules.length ? dataTable(['When', 'Do', 'About', 'State', ''], ruleRows, '') :
      '<p style="color:var(--text-secondary);font-size:13px">No rules yet. A rule is "when X happens, do Y" — start with the one thing you keep doing by hand.</p>') +
    (queue.length ? '<h4 style="margin:18px 0 6px">Waiting to go out (' + queue.length + ')</h4>' + dataTable(['What', 'When', 'State'], qRows, '') : '');
  el.innerHTML = card('Alert rules', body);
}

function ntAddRule() {
  showModal('New alert rule',
    '<div class="form-group"><label>When this happens</label><input type="text" id="ntrTrigger" placeholder="deal.stalled" autofocus>' +
      '<p style="color:var(--text-secondary);font-size:12px;margin:4px 0 0">The event name this system publishes — for example <code>deal.stalled</code>, <code>contact.created</code>, <code>booking.confirmed</code>.</p></div>' +
    // These four are the API's own enum (src/notifications/handlers.rs valid_actions). An invented
    // "webhook" option here answered 422 on save — the screen must not offer a value the route refuses.
    '<div class="form-group"><label>Do this</label><select id="ntrAction">' +
      '<option value="in_app">Put it in this feed</option>' +
      '<option value="send_email">Send an email</option>' +
      '<option value="send_sms">Send a text message</option>' +
      '<option value="send_whatsapp">Send a WhatsApp message</option></select></div>' +
    '<div class="form-group"><label>About (optional)</label><input type="text" id="ntrTarget" placeholder="deal"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="ntrSave">Create rule</button>');
  document.getElementById('ntrSave').onclick = async function () {
    const trigger_event = (document.getElementById('ntrTrigger').value || '').trim();
    const action = document.getElementById('ntrAction').value;
    const target_entity = (document.getElementById('ntrTarget').value || '').trim();
    if (!trigger_event) { toast('Name the event first', 'error'); return; }
    try {
      await API.post('/notifications/rules', { trigger_event: trigger_event, action: action, target_entity: target_entity || null, is_active: true });
      closeModal(); toast('Rule created', 'success'); ntLoadRules();
    } catch (e) { toast('Could not create it: ' + (e.message || e), 'error'); }
  };
}

document.addEventListener('click', async function (ev) {
  const t = ev.target; if (!t || !t.closest) return;
  if (t.closest('[data-ntr-add]')) { ev.preventDefault(); ntAddRule(); return; }
  const tg = t.closest('[data-ntr-toggle]');
  if (tg) {
    ev.preventDefault();
    const id = tg.getAttribute('data-ntr-toggle');
    const nowActive = tg.getAttribute('data-ntr-active') === '1';
    try { await API.call('PATCH', '/notifications/rules/' + encodeURIComponent(id), { is_active: !nowActive }); toast(nowActive ? 'Rule paused' : 'Rule switched on', 'success'); ntLoadRules(); }
    catch (e) { toast('Could not change it: ' + (e.message || e), 'error'); }
    return;
  }
  const del = t.closest('[data-ntr-del]');
  if (del) {
    ev.preventDefault();
    if (!confirmThen('Remove this alert rule? Nothing already sent is affected.')) return;
    try { await API.del('/notifications/rules/' + encodeURIComponent(del.getAttribute('data-ntr-del'))); toast('Rule removed', 'success'); ntLoadRules(); }
    catch (e) { toast('Could not remove it: ' + (e.message || e), 'error'); }
  }
});
// The feed is loaded HERE, with the alert rules (measured 2026-11-29: this override replaced the
// loader that called loadNotifications, so opening Notifications left 'Loading notifications...'
// spinning for ever while the header bell counted 1 unread).
TAB_LOADERS['notifications'] = function () { loadNotifications(); ntLoadRules(); };

// A BROADCAST is not a campaign: a campaign drips a sequence to people enrolled one at a time, a broadcast
// mails one message once to a whole list or tag (David, 2026-11-26). It earns its own tab because the
// audience rule is the point, and hiding it inside the campaign wizard is how it went missing.
TAB_RENDERERS['broadcast'] = function () {
  return pageHeader('Broadcast', 'One message, sent once, to a list or to everyone with a tag',
    '<div class="card"><div class="card-body" id="bcHost"><div class="loading-wrap"><div class="spinner"></div> Loading audiences…</div></div></div>');
};
TAB_LOADERS['broadcast'] = function () { bcLoad(); };
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['messages'] = () => {
    return pageHeader('Messages', 'Send and manage communications',
      '<button class="btn btn-primary btn-sm" onclick="showComposeModal()">✏️ Compose</button>') +
    '<div id="messagesContent">' +
      card('Recent Messages', '<div id="messagesList"><div class="loading-wrap"><div class="spinner"></div> Loading messages...</div></div>',
        '<button class="btn btn-secondary btn-sm" onclick="switchTab(&#39;integrations&#39;)">🔌 Integration Center</button>') +
    '</div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['notifications'] = () => {
    // Real notification feed. The panel that used to live here was four hardcoded toggle
    // switches and a Save button wired to nothing, while the backend served a complete
    // per-user notification API (list / unread-count / read-all / :id/read) that no surface
    // ever called. This page + the header bell now drive those routes.
    return pageHeader('Notifications', 'Platform notifications and alerts',
      '<button class="btn btn-secondary btn-sm" onclick="markAllNotificationsRead()">✓ Mark all read</button>') +
    '<div id="notifList"><div class="loading-wrap"><div class="spinner"></div> Loading notifications...</div></div>' +
    '<div id="ntRulesWrap" style="margin-top:16px"></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['messages'] = async () => { await loadMessagesTab(); };

// NOTE: there is deliberately NO second `TAB_LOADERS['notifications']` assignment below. One existed
// until 2026-12-03 and it OVERWROTE the loader above with `loadNotifications()` alone, so the alert
// rules + pending queue (ntLoadRules → `#ntRulesWrap`) never rendered: the Notifications screen showed
// the feed and an empty strip where "create an alert rule" and the queued alerts belong. Measured live
// (probe 2026-12-03): #ntRulesWrap innerHTML length 0 after opening the tab. One loader, both panels.

