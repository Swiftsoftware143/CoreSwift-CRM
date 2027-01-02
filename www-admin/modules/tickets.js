/* CoreSwift ADMIN console module: tickets
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ONE PRESS FROM "I want to buy" TO THE PLAN SEATED (cron 2026-11-18).
// A customer who asks for a plan files a ticket whose subject is "Plan request at signup: <Plan>
// plan" (src/tickets/handlers.rs::file_signup_plan_request). An operator admin's queue carries those
// rows too (tenant_id IS NULL — see list_tickets), but the row offered only "View": answering a sale
// meant leaving the queue, finding the workspace by hand on the tenant-plan panel, picking the plan a
// second time and pressing Assign. With no self-serve checkout on this installation that queue IS the
// money path, so the row now carries the action. It decides nothing on its own: the plan comes from
// the ticket's own subject, the workspace from the ticket's own contact email, the operator confirms,
// and the write is the SAME PUT /api/admin/tenants/{id}/plan the tenant-plan panel uses — so this
// action can never seat a plan the panel could not. Every unknown (no workspace with that email, no
// plan of that name on sale) is named out loud and changes nothing.
async function seatPlanFromTicket(id) {
  const t = (STATE.tickets || []).find(x => String(x.id) === String(id));
  if (!t) { toast('That ticket is no longer in the list — reopen the tab.', 'error'); return; }
  const subj = t.subject || t.title || '';
  const m = subj.match(/plan request[^:]*:\s*(.+?)\s+plan\b/i);
  const wantedName = (m && m[1] ? m[1] : '').trim();
  const email = String(t.contact_email || '').trim().toLowerCase();
  if (!wantedName) { toast('This request does not name a plan — open it and read the message.', 'error'); return; }
  if (!email) { toast('This request carries no contact email, so no account can be matched.', 'error'); return; }
  try {
    if (!TP_TENANTS.length) TP_TENANTS = ((await API.get('/admin/tenants')) || {}).tenants || [];
    if (!TP_PLANS.length) TP_PLANS = famList(await API.get('/billing/plans'), 'plans');
    const tenant = TP_TENANTS.find(x =>
      String(x.owner_email || '').toLowerCase() === email || String(x.email || '').toLowerCase() === email);
    const plan = TP_PLANS.find(p => String(p.name || '').toLowerCase() === wantedName.toLowerCase())
              || TP_PLANS.find(p => String(p.slug || '').toLowerCase() === wantedName.toLowerCase());
    if (!tenant) { toast('No account is owned by ' + email + ' yet — seat the plan from the tenant-plan panel once it exists.', 'error'); return; }
    if (!plan) { toast('No plan on sale is called "' + wantedName + '" — pick it on the tenant-plan panel.', 'error'); return; }
    if (!window.confirm('Seat the ' + plan.name + ' plan on "' + (tenant.name || tenant.slug) + '"?\n\nNothing is charged here — this only changes the plan the account is on.')) return;
    const r = await API.put('/admin/tenants/' + encodeURIComponent(tenant.id) + '/plan', { plan_slug: plan.slug });
    const got = (r && r.plan && (r.plan.name || r.plan.slug)) || plan.name;
    toast('Seated: ' + (tenant.name || tenant.slug) + ' is on ' + got, 'success');
    setTimeout(() => { try { switchTab('tickets'); } catch(_){} }, 700);
  } catch (e) {
    toast('Could not seat the plan: ' + planGateText(e), 'error');
  }
}

// The two pickers read the app's OWN lists — GET /api/admin/tenants (names, platform-gated) and
// GET /api/billing/plans (active tiers) — both already used by other panels of this console.
let TP_TENANTS = [], TP_PLANS = [];

// HELD MESSAGES (David 2026-01-01) — same panel and same "Not spam" as the workspace console.
function heldReasonText(r) {
  const parts = String(r || '').split(',').map(function (s) { return s.trim(); }).filter(Boolean);
  const map = { many_links: 'too many links', throwaway_email: 'throwaway email address', repeated_text: 'repeated text' };
  return parts.length ? parts.map(function (p) { return map[p] || p.replace(/_/g, ' '); }).join(', ') : 'looks like spam';
}
function renderHeldPanel(d) {
  const box = document.getElementById('tkHeld');
  if (!box) return;
  const rows = (d && Array.isArray(d.held)) ? d.held : [];
  const n = (d && typeof d.count === 'number') ? d.count : rows.length;
  if (!n) {
    box.innerHTML = '<div style="font-size:12.5px;color:var(--text-secondary)">Held as possible spam: 0. Nothing is waiting for review.</div>';
    return;
  }
  let html = '<div class="card" style="border-color:#f59e0b"><div class="card-body">' +
    '<div style="font-weight:700;margin-bottom:4px">⚠ ' + n + ' held as possible spam</div>' +
    '<div style="font-size:12.5px;color:var(--text-secondary);margin-bottom:8px">' +
      'These came through a public form and looked like spam, so nothing was sent or routed. Read each one — if it is a real lead, press Not spam and it joins the queue like any other.' +
    '</div>';
  rows.forEach(function (t) {
    const when = t.created_at ? new Date(t.created_at).toLocaleString() : '';
    const who = t.contact_email || '';
    html += '<div style="display:flex;gap:8px;align-items:flex-start;padding:6px 0;border-top:1px solid var(--border)">' +
      '<div style="flex:1;min-width:0">' +
        '<div style="font-size:13px;font-weight:600">' + escapeHtml(t.subject || '(no subject)') + '</div>' +
        '<div style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(who) + (who && (when || t.source) ? ' · ' : '') +
          escapeHtml(t.source || '') + (t.source && when ? ' · ' : '') + escapeHtml(when) +
          ' · held because: ' + escapeHtml(heldReasonText(t.spam_reason)) + '</div>' +
        (t.description ? '<div style="font-size:12px;color:var(--text-secondary);white-space:pre-wrap;max-height:60px;overflow:hidden">' + escapeHtml(t.description) + '</div>' : '') +
      '</div>' +
      '<button class="btn btn-primary btn-xs" onclick="releaseHeldTicket(\'' + escapeHtmlAttr(String(t.id)) + '\')" title="This is a real lead — put it back in the queue">Not spam</button>' +
      '<button class="btn btn-ghost btn-xs" onclick="openTicket(\'' + escapeHtmlAttr(String(t.id)) + '\')">View</button>' +
    '</div>';
  });
  html += '</div></div>';
  box.innerHTML = html;
}
async function releaseHeldTicket(id) {
  try {
    const r = await API.post('/tickets/' + encodeURIComponent(id) + '/not-spam', {});
    toast('Ticket #' + ((r && r.number) ? r.number : '') + ' is back in the queue as a normal ticket.', 'success');
    renderTab('tickets');
  } catch (e) {
    toast('Could not release that message: ' + ((e && e.message) ? e.message : e), 'error');
  }
}

/* The promise stamped on a ticket, in plain language.
   Migration 163 put `first_response_due` / `resolution_due` on every ticket and the helpdesk SLA
   tick records approaching/breached events on the ticket's own timeline, but the list never showed
   the deadline itself — an operator could only discover a promise had been missed after it had been
   (and the tick, until now, reported failure every time it fired, so even that was unreliable).
   This cell shows the NEAREST promise still owed: the first reply until it is answered, the
   resolution after that, and a dash once both are settled. A satisfied promise never renders as
   overdue, and the badge colour says which side of the line it is on. */
/* AUTOMATED-REPORT TRIAGE (2026-11-19). This queue is fed by the app's OWN support address, so
   MACHINE mail arrives looking exactly like a customer: DMARC/Yahoo feedback-loop complaints
   ("Report Domain: …"), bounce notices (mailer-daemon / bounces-… / sender-sib), and cold marketing
   email. Measured live 2026-11-19: 14 of 14 queue rows were automated and not one was a customer,
   so the single screen that must never lose a customer was entirely noise. The classifier below is
   deliberately conservative — it matches only signatures a genuine customer's own message cannot
   carry (a DMARC report's subject line, a bounce envelope sender, a bulk-mail subject). Rows are
   SEPARATED, never dropped: the count stays on the screen and one press lists them.
   Returns 'complaint' | 'bounce' | 'spam' | ''. */
function automatedTicketKind(t) {
  var subj = String((t && (t.subject || t.title)) || '');
  var from = String((t && (t.contact_email || t.requester || t.contact)) || '').toLowerCase();
  if (/report domain:|report-id:|feedback report/i.test(subj) || /@dmarc\.|^abuse@/.test(from)) return 'complaint';
  if (/^(bounces-|mailer-daemon|postmaster@)/.test(from) || /(sender-sib\.com|bounce\.)/.test(from)) return 'bounce';
  // A vendor's own promotional mailbox ("marketing@discover.<vendor>", "news@…") is bulk mail to the
  // support address, not a customer asking for help. Narrow on purpose: the LOCAL PART must be one of
  // these words, so a customer whose own address is marketing@… still lands in the customer list.
  if (/^(marketing|news|newsletter|promo|promotions|offers|deals|events)@/.test(from)) return 'spam';
  if (/(limited time offer|black friday|redefine your style|luxury watch|best price|guest post|seo (services|package)|crypto|casino)/i.test(subj)) return 'spam';
  return '';
}

function slaPlaque(t) {
  var now = Date.now();
  var span = function (ms) {
    var m = Math.round(ms / 60000);
    if (m < 1) return 'under a minute';
    if (m < 60) return m + ' min';
    var h = Math.floor(m / 60), r = m % 60;
    if (h < 24) return h + ' h' + (r ? ' ' + r + ' min' : '');
    return Math.floor(h / 24) + ' d' + (h % 24 ? ' ' + (h % 24) + ' h' : '');
  };
  var parse = function (s) { var v = s ? Date.parse(s) : NaN; return isNaN(v) ? null : v; };
  var owed = function (dueStr, metStr, label) {
    var due = parse(dueStr);
    if (due === null) return null;
    if (parse(metStr) !== null) return null;          // the promise was kept: nothing outstanding
    return { due: due, late: due < now, text: label + (due < now ? ' breached ' + span(now - due) + ' ago' : ' in ' + span(due - now)) };
  };
  var live = [
    owed(t.first_response_due, t.first_responded_at, 'reply'),
    owed(t.resolution_due, t.solved_at, 'resolve')
  ].filter(function (x) { return x !== null; });
  if (!live.length) return '<span class="badge badge-muted" title="No response promise is outstanding">—</span>';
  live.sort(function (a, b) { return a.due - b.due; });
  var w = live[0];
  var cls = w.late ? 'badge-error' : (w.due - now < 3600000 ? 'badge-warning' : 'badge-muted');
  return '<span class="badge ' + cls + '" title="The response clock this ticket was given">' + escapeHtml(w.text) + '</span>';
}

/* Close every automated ticket of one kind (2026-11-19). The operator presses "Close the N cold-email
   rows" on the Support screen: each row is PATCHed to status 'closed' through the SAME route the ticket
   modal uses (so the server's own transition rules decide), then the tab re-renders. Complaints and
   bounces are deliberately NOT bulk-closable from here — they are the deliverability signal and deserve
   a read first. Nothing is ever deleted. */
async function closeAutomatedTickets(kind) {
  const list = (STATE.autoTickets || []).filter(t => automatedTicketKind(t) === kind);
  if (!list.length) { toast('Nothing to close', 'success'); return; }
  if (!window.confirm('Close ' + list.length + ' automated ' + kind + ' row' + (list.length === 1 ? '' : 's') + '? Nothing is deleted.')) return;
  let ok = 0, bad = 0;
  for (const t of list) {
    try { await API.patch('/tickets/' + t.id, { status: 'closed' }); ok++; }
    catch (e) { bad++; }
  }
  toast('Closed ' + ok + ' row' + (ok === 1 ? '' : 's') + (bad ? ' — ' + bad + ' could not be closed' : ''), bad ? 'error' : 'success');
  if (TAB_LOADERS && typeof TAB_LOADERS['tickets'] === 'function') await TAB_LOADERS['tickets']();
}

// ── Saved answers (helpdesk canned replies) ───────────────────────────────────────────────
// Backed by routes that shipped with NO screen: GET/POST /api/helpdesk/canned,
// PATCH/DELETE /api/helpdesk/canned/:id and POST /api/helpdesk/canned/:id/render
// (src/helpdesk/canned.rs). An agent could neither write a saved answer nor use one while
// replying — the only door was curl. Everything below reads and writes those routes; the
// placeholder list is the renderer's own vocabulary, filled on the SERVER for the ticket in
// front of the agent, so the text they send is the text they were shown.
async function showCannedAnswers() {
  let html = '<p style="color:var(--text-secondary);margin-bottom:10px">Replies you send often. ' +
    'Placeholders are filled when you insert one: <code>{{contact.first_name}}</code> ' +
    '<code>{{ticket.number}}</code> <code>{{agent.first_name}}</code> <code>{{site.name}}</code></p>';
  html += '<div id="cannedListWrap"><div class="loading-wrap"><div class="spinner"></div> Loading saved answers...</div></div>';
  html += '<div class="card" style="margin-top:12px"><div class="card-header">New saved answer</div><div class="card-body">' +
    '<div class="form-group"><label>Title</label><input type="text" id="cnTitle" placeholder="Refund approved"></div>' +
    '<div class="form-group"><label>Shortcut (optional)</label><input type="text" id="cnShortcut" placeholder="refund"></div>' +
    '<div class="form-group"><label>Answer</label><textarea rows="4" id="cnBody" placeholder="Hi {{contact.first_name}}, we have approved your refund on ticket {{ticket.number}}."></textarea></div>' +
    '<button class="btn btn-primary" id="cnSave" onclick="saveCannedAnswer()">Save answer</button>' +
    '</div></div>';
  showModal('\uD83D\uDCAC Saved answers', html, '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
  await loadCannedAnswers();
}
async function loadCannedAnswers() {
  const wrap = document.getElementById('cannedListWrap');
  if (!wrap) return;
  try {
    const d = await API.get('/helpdesk/canned');
    const rows = (d && d.replies) || [];
    if (!rows.length) {
      wrap.innerHTML = '<p style="color:var(--text-secondary)">No saved answers yet. Create the first one below.</p>';
      return;
    }
    wrap.innerHTML = '<div class="config-list">' + rows.map(r =>
      '<div class="config-item"><div class="config-info"><div class="config-label">' + escapeHtml(String(r.title || '')) +
      (r.shortcut ? ' <span class="badge badge-muted">/' + escapeHtml(String(r.shortcut)) + '</span>' : '') +
      ' <span class="badge badge-muted">used ' + Number(r.use_count || 0) + '\u00d7</span></div>' +
      '<div class="config-desc" style="white-space:pre-wrap">' + escapeHtml(String(r.body_md || '').slice(0, 180)) + '</div></div>' +
      '<button class="btn btn-ghost btn-sm" onclick="deleteCannedAnswer(\'' + escapeHtmlAttr(String(r.id)) + '\')">Delete</button></div>'
    ).join('') + '</div>';
  } catch (e) {
    wrap.innerHTML = '<p style="color:var(--error)">Could not load saved answers: ' + escapeHtml(String((e && e.message) || e)) + '</p>';
  }
}
async function saveCannedAnswer() {
  const title = ((document.getElementById('cnTitle') || {}).value || '').trim();
  const shortcut = ((document.getElementById('cnShortcut') || {}).value || '').trim();
  const body = ((document.getElementById('cnBody') || {}).value || '').trim();
  if (!title) { toast('A saved answer needs a title', 'error'); return; }
  if (!body) { toast('A saved answer needs some text', 'error'); return; }
  const btn = document.getElementById('cnSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Saving...'; }
  try {
    await API.post('/helpdesk/canned', { title: title, shortcut: shortcut || null, body_md: body });
    toast('Saved answer created', 'success');
    ['cnTitle', 'cnShortcut', 'cnBody'].forEach(function (i) { const el = document.getElementById(i); if (el) el.value = ''; });
    await loadCannedAnswers();
  } catch (e) {
    toast('Could not save the answer: ' + ((e && e.message) || e), 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Save answer'; }
  }
}
async function deleteCannedAnswer(id) {
  if (!confirm('Delete this saved answer? Replies already sent are not affected.')) return;
  try {
    await API.del('/helpdesk/canned/' + encodeURIComponent(id));
    toast('Saved answer deleted', 'success');
    await loadCannedAnswers();
  } catch (e) {
    toast('Could not delete the answer: ' + ((e && e.message) || e), 'error');
  }
}
// Insert one into the reply box of the ticket on screen. The SERVER fills the placeholders for
// THIS ticket (POST /api/helpdesk/canned/:id/render {ticket_id}) so no braces can reach a
// customer, and the insert APPENDS: an agent who has already typed a line keeps it.
async function insertCannedAnswer(ticketId) {
  const sel = document.getElementById('tkCannedPick');
  const box = document.getElementById('tkReplyBox');
  if (!sel || !box || !sel.value) return;
  try {
    const r = await API.post('/helpdesk/canned/' + encodeURIComponent(sel.value) + '/render', { ticket_id: ticketId });
    const text = (r && r.text) || '';
    box.value = box.value.trim() ? (box.value.replace(/\s+$/, '') + '\n\n' + text) : text;
    box.focus();
    toast('Saved answer inserted', 'success');
  } catch (e) {
    toast('Could not insert the saved answer: ' + ((e && e.message) || e), 'error');
  } finally {
    sel.value = '';
  }
}
async function openTicket(id) {
  try {
    const data = await API.get('/tickets/' + id);
    const t = (data && data.ticket) || {};
    const msgs = (data && data.messages) || [];
    let html = '<div class="card"><div class="card-body">' +
      '<p style="margin-bottom:8px"><strong>' + escapeHtml(t.subject || 'Ticket') + '</strong></p>' +
      '<p style="color:var(--text-secondary);white-space:pre-wrap">' + escapeHtml(t.description || '') + '</p>' +
      '<p style="color:var(--text-muted);font-size:12px">Status: ' + escapeHtml(t.status || 'open') +
      ' · Priority: ' + escapeHtml(t.priority || 'medium') + ' · Source: ' + escapeHtml(t.source || 'form') + '</p>' +
      // CS-22: what the customer needs in order to see this request in the 💬 My Support portal —
      // their address plus a reference. The ticket id is already on screen; nothing is hardcoded.
      '<p style="color:var(--text-muted);font-size:12px">Customer portal reference: <code>' +
        escapeHtml(String(t.id || id).slice(0, 8)) + '</code> — the customer opens My Support and signs in with their email address and this reference.</p>' +
      '</div></div>';
    html += '<div class="card" style="margin-top:12px"><div class="card-header">Thread</div><div class="card-body">';
    if (!msgs.length) {
      html += '<p style="color:var(--text-secondary)">No replies yet.</p>';
    } else {
      msgs.forEach(m => {
        html += '<div style="border-left:3px solid var(--border);padding:6px 10px;margin-bottom:8px">' +
          '<div style="font-size:12px;color:var(--text-muted)">' + escapeHtml(m.sender_type || '') + ' · ' +
          escapeHtml(m.created_at ? new Date(m.created_at).toLocaleString() : '') + '</div>' +
          '<div style="white-space:pre-wrap">' + escapeHtml(m.message || '') + '</div></div>';
      });
    }
    // The saved-answer picker only appears when this workspace has some — an empty select is a
    // control that can only do nothing. A failed read never removes the reply box itself.
    let cannedPick = '';
    try {
      const canned = await API.get('/helpdesk/canned');
      const saved = (canned && canned.replies) || [];
      if (saved.length) {
        cannedPick = '<div class="form-group"><label>Insert a saved answer</label>' +
          '<select id="tkCannedPick" onchange="insertCannedAnswer(\'' + escapeHtmlAttr(String(id)) + '\')">' +
          '<option value="">Choose a saved answer\u2026</option>' +
          saved.map(r => '<option value="' + escapeHtmlAttr(String(r.id)) + '">' + escapeHtml(String(r.title || '')) +
            (r.shortcut ? ' (/' + escapeHtml(String(r.shortcut)) + ')' : '') + '</option>').join('') +
          '</select></div>';
      }
    } catch (e) { /* the reply box still works without the picker */ }
    html += cannedPick;
    html += '<div class="form-group"><label>Reply</label><textarea rows="3" id="tkReplyBox"></textarea></div>';
    html += '</div></div>';
    showModal('🎫 ' + escapeHtml(t.subject || 'Ticket'), html,
      '<button class="btn btn-ghost" onclick="deleteTicket(\'' + id + '\')" style="color:#dc2626;margin-right:auto">Delete…</button>' +
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
      '<button class="btn btn-primary" onclick="replyTicket(\'' + id + '\')">Send reply</button>', true);
  } catch (e) {
    toast('Could not open the ticket: ' + e.message, 'error');
  }
}

// ── Delete a ticket (2026-12-10) ────────────────────────────────────────────────────────────────
// DELETE /api/tickets/:id ships with the handler since 2026-12-02 (it drops the ticket and the bell
// notices that point at it in one transaction), and this console never called it — a junk or spam row
// could not be removed here any more than in the customer console. Added to both consoles: one route,
// one behaviour, no second implementation of the delete itself.
async function deleteTicket(id) {
  if (!confirm('Delete this ticket for ever? Its messages, and the bell notices that point at it, go with it. This cannot be undone.')) return;
  try {
    await API.del('/tickets/' + encodeURIComponent(id));
    closeModal();
    toast('Ticket deleted', 'success');
    switchTab('tickets');
  } catch (e) {
    toast('Could not delete the ticket: ' + ((e && e.message) ? e.message : e), 'error');
  }
}
async function replyTicket(id) {
  const el = document.getElementById('tkReplyBox');
  const message = el ? el.value.trim() : '';
  if (!message) { toast('Write a reply first', 'error'); return; }
  try {
    // CS-22: a reply written in the tenant console is the STAFF side of the thread. It used to be
    // stored as sender_type 'contact', which made the agent's own answer read as the customer's —
    // wrong in this console and wrong in the customer portal, where 'contact' renders as "you".
    await API.post('/tickets/' + id + '/messages', { message: message, sender_type: 'agent' });
    toast('Reply sent', 'success');
    openTicket(id);
  } catch (e) { toast('Reply failed: ' + e.message, 'error'); }
}
function showAddTicketModal(){ showModal('New Ticket', '<div class="form-group"><label>Subject</label><input type="text" id="newTicketSubject"></div><div class="form-group"><label>Description</label><textarea rows="4" id="newTicketDesc"></textarea></div><div class="form-group"><label>Priority</label><select id="newTicketPriority"><option value="low">Low</option><option value="medium" selected>Normal</option><option value="high">High</option><option value="urgent">Urgent</option></select></div>', '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="newTicketCreate" onclick="createTicket()">Create</button>'); }
// Wired to POST /api/tickets (src/tickets/handlers.rs::create_ticket). This control used to close
// the modal and toast "Ticket created" issuing NO request, so the operator was told a ticket
// existed while `tickets` held nothing. Body {subject(required), description, priority}; the app's
// own priority CHECK is low|medium|high|urgent (default 'medium'), so the old "Normal" label is
// stored as 'medium' and the others map to the real column values. Refresh:
// TAB_LOADERS['tickets'] -> GET /api/tickets.
async function createTicket(){
  const subject=((document.getElementById('newTicketSubject')||{}).value||'').trim();
  const description=((document.getElementById('newTicketDesc')||{}).value||'').trim();
  const priority=((document.getElementById('newTicketPriority')||{}).value||'medium');
  if(!subject){ toast('Ticket subject is required','error'); return; }
  const btn=document.getElementById('newTicketCreate');
  if(btn){ btn.disabled=true; btn.textContent='Creating...'; }
  try {
    await API.post('/tickets', { subject: subject, description: description || null, priority: priority });
    closeModal();
    toast('Ticket created','success');
    if (TAB_LOADERS['tickets']) TAB_LOADERS['tickets']();
  } catch(e){
    toast('Could not create ticket: '+((e&&e.message)||e),'error');
    if(btn){ btn.disabled=false; btn.textContent='Create'; }
  }
}
TAB_RENDERERS['tickets'] = () => {
    return pageHeader('Support Tickets', 'Manage customer support tickets',
      '<button class="btn btn-secondary btn-sm" onclick="showCannedAnswers()">\uD83D\uDCAC Saved answers</button> ' +
      '<button class="btn btn-primary btn-sm" onclick="showAddTicketModal()">+ New Ticket</button>') +
    '<div id="tkHeld" style="margin-bottom:10px"></div>' +
    '<div id="ticketsTable"><div class="loading-wrap"><div class="spinner"></div> Loading tickets...</div></div>';
  };

TAB_LOADERS['tickets'] = async () => {
    const ticketsTableEl = document.getElementById('ticketsTable');
    if (!ticketsTableEl) return;
    try {
      // CS-22: the API answers {tickets, count} — `Array.isArray` on that is false, which is why
      // this tab always said "No support tickets" no matter what the customer had raised.
      const resp = await API.get('/tickets');
      // WHAT THE BOT TRAPS HELD (David 2026-01-01): count + list + "Not spam" on this console too.
      let held = { count: 0, held: [] };
      try { held = await API.get('/tickets/spam-held'); } catch (e) {}
      renderHeldPanel(held);
      if (resp && resp.portal_url) STATE.portalUrl = resp.portal_url;   // CS-22
      const tickets = Array.isArray(resp) ? resp : ((resp && resp.tickets) || []);
      let rows = [];
      if (Array.isArray(tickets)) {
        // The ask itself is kept: a plan request's row needs the ticket's own subject and contact
        // email to resolve the plan and the workspace (see seatPlanFromTicket below).
        STATE.tickets = tickets;
        const rowOf = t => {
          const subj = t.subject || t.title || '';
          const actions = `<button class="btn btn-ghost btn-xs" onclick="openTicket('${t.id}')">View</button>` +
            (/plan request/i.test(subj)
              ? ` <button class="btn btn-primary btn-xs" onclick="seatPlanFromTicket('${t.id}')" title="Seat the plan this request names on the workspace that asked">Seat this plan</button>`
              : '');
          return [
          escapeHtml(subj || '—'),
          `<span class="badge ${t.status==='open'?'badge-error':t.status==='in_progress'?'badge-warning':'badge-success'}">${escapeHtml(t.status||'open')}</span>`,
          escapeHtml(t.priority || 'medium'),
          slaPlaque(t),
          escapeHtml(t.contact_name || t.contact_email || t.requester || '—'),
          escapeHtml(t.created_at ? new Date(t.created_at).toLocaleDateString() : '—'),
          actions
          ];
        };
        // Split the queue: customer tickets stay on top; machine mail is listed, counted and never
        // silently dropped (see automatedTicketKind above for why this split exists).
        // Closed machine rows are kept in the database but hidden here: the bucket is a WORK list, so
        // pressing Close must visibly empty it. The count of what was closed is stated, never silent.
        const automatedAll = tickets.filter(t => automatedTicketKind(t));
        const automated = automatedAll.filter(t => (t.status || 'open') !== 'closed');
        const closedAuto = automatedAll.length - automated.length;
        const human = tickets.filter(t => !automatedTicketKind(t));
        STATE.autoTickets = automated;
        rows = human.slice(0, 50).map(rowOf);
        const nC = automated.filter(t => automatedTicketKind(t) === 'complaint').length;
        const nB = automated.filter(t => automatedTicketKind(t) === 'bounce').length;
        const nS = automated.filter(t => automatedTicketKind(t) === 'spam').length;
        const autoBlock = automated.length ? `
          <details class="card" style="margin-top:14px"${human.length ? '' : ' open'}>
            <summary style="cursor:pointer;padding:12px 16px;font-weight:600">
              🤖 Automated reports &amp; spam — ${automated.length} (${nC} spam complaint${nC===1?'':'s'}, ${nB} bounce${nB===1?'':'s'}, ${nS} cold email${nS===1?'':'s'})
            </summary>
            <div style="padding:0 16px 14px">
              <p style="color:var(--text-secondary);font-size:0.85rem;margin:8px 0 10px">
                A <strong>spam complaint</strong> is a recipient pressing “mark as spam” on mail this platform sent —
                the one signal that predicts deliverability trouble, so read those first. A <strong>bounce</strong> is a
                delivery that failed; cold email is unsolicited marketing sent to the support address. None of them is a
                customer waiting for an answer. Closing a row deletes nothing and charges nothing.
              </p>
              ${nS ? `<p style="margin:0 0 10px"><button class="btn btn-ghost btn-xs" onclick="closeAutomatedTickets('spam')">Close the ${nS} cold-email row${nS===1?'':'s'}</button></p>` : ''}
              ${closedAuto ? `<p style="color:var(--text-muted);font-size:0.8rem;margin:0 0 10px">${closedAuto} already-closed automated row${closedAuto===1?'':'s'} hidden from this list.</p>` : ''}
              ${dataTable(['Kind','Subject','Status','From','Created',''], automated.slice(0, 50).map(t => [
                `<span class="badge badge-muted">${escapeHtml(automatedTicketKind(t))}</span>`,
                escapeHtml(t.subject || t.title || '—'),
                escapeHtml(t.status || 'open'),
                escapeHtml(t.contact_name || t.contact_email || t.requester || '—'),
                escapeHtml(t.created_at ? new Date(t.created_at).toLocaleDateString() : '—'),
                `<button class="btn btn-ghost btn-xs" onclick="openTicket('${t.id}')">View</button>`
              ]), '')}
            </div>
          </details>` : '';
        // An empty customer list says so in one sentence instead of an empty grid plus a stock line.
        const humanTable = human.length
          ? dataTable(['Subject','Status','Priority','SLA','Contact','Created',''], rows, '')
          : `<div class="card"><div class="card-body"><p style="color:var(--text-secondary);margin:0">`
            + (automated.length
                ? 'No CUSTOMER tickets — every row in the queue is machine mail, listed below.'
                : 'No support tickets. Great job keeping customers happy!')
            + `</p></div></div>`;
        ticketsTableEl.innerHTML = humanTable + autoBlock;
      } else {
        ticketsTableEl.innerHTML = dataTable(
          ['Subject','Status','Priority','SLA','Contact','Created',''], [],
          'No support tickets. Great job keeping customers happy!'
        );
      }
    } catch(e) {
      // A 402 here is the PLAN GATE on GET /api/tickets, not a broken endpoint. Measured live
      // 2026-10-16: a free-plan operator workspace read "Tickets endpoint: Payment required" — the
      // internal transport words — while the server had answered "Support tickets is not available on
      // your current plan. Upgrade to access it.". Name the limit, like the tenant console does.
      ticketsTableEl.innerHTML = (e && e.planGate)
        ? `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">🔒 ${escapeHtml(planGateText(e))}</p></div></div>`
        : `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Tickets endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
