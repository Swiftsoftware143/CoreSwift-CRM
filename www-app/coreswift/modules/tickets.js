/* CoreSwift console module: tickets
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// CS-22: the old modal only toasted "Ticket created" and posted nothing.
function showAddTicketModal(){
  showModal('New Ticket',
    '<div class="form-group"><label>Subject</label><input type="text" id="tkSubject"></div>' +
    '<div class="form-group"><label>Description</label><textarea rows="4" id="tkBody"></textarea></div>' +
    '<div class="form-group"><label>Priority</label><select id="tkPriority"><option value="low">Low</option><option value="medium" selected>Normal</option><option value="high">High</option><option value="urgent">Urgent</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" onclick="createTicket()">Create</button>');
}
async function createTicket(){
  const v = id => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const subject = v('tkSubject');
  if (!subject) { toast('A subject is required', 'error'); return; }
  try {
    await API.post('/tickets', { subject: subject, description: v('tkBody'), priority: v('tkPriority') || 'medium' });
    closeModal(); toast('Ticket created', 'success'); renderTab('tickets');
  } catch(e) { toast((e && e.planGate) ? planGateText(e) : 'Could not create the ticket: ' + planGateText(e), 'error'); }
}

// ── Delete a ticket (2026-12-10) ────────────────────────────────────────────────────────────────
// `DELETE /api/tickets/:id` has existed since 2026-12-02 (it removes the ticket and the bell notices
// that point at it in one transaction), but NO screen ever called it: a census of every console module
// found zero DELETE calls on /tickets. So junk rows, spam and a probe's leftover ("ZZPROBE …") could
// never leave the queue, and because the notice cleanup lives inside that same delete, the unread bell
// entries stayed for ever too. This is the control that reaches the route the server already had.
function deleteTicket(id) {
  confirmThen('Delete this ticket for ever? Its messages, and the bell notices that point at it, go with it. This cannot be undone.', async function () {
    try {
      await API.del('/tickets/' + encodeURIComponent(id));
      closeModal();
      toast('Ticket deleted', 'success');
      renderTab('tickets');
    } catch (e) {
      toast('Could not delete the ticket: ' + ((e && e.message) ? e.message : e), 'error');
    }
  });
}

// ── Ticket views (David, 2026-11-14) ─────────────────────────────────────────────────────────────
// The queue is only usable if it can be narrowed to the work in front of you: mine, unassigned, waiting
// on the customer, due soon, handed off by the AI. Each is a predicate the SERVER applies, so the list
// and the counts can never disagree with what the database holds.
const TICKET_VIEWS = [
  ['open',       'Open'],
  ['mine',       'My open'],
  ['unassigned', 'Unassigned'],
  ['waiting',    'Waiting on client'],
  ['due',        'Due soon'],
  ['ai',         'AI handed off'],
  ['all',        'All']
];

// HELD MESSAGES (David 2026-01-01). A suspicious public-form submission is stored with
// spam_held = true and never notified or routed. This panel shows how many are waiting and what
// they were, and "Not spam" turns one back into a normal ticket (POST /tickets/:id/not-spam).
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
      'These came through a public form and looked like spam, so nothing was sent or routed. Read each one — if it is a real lead, press Not spam and it joins your tickets like any other.' +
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
    toast('Ticket #' + ((r && r.number) ? r.number : '') + ' is back in your queue as a normal ticket.', 'success');
    renderTab('tickets');
  } catch (e) {
    toast('Could not release that message: ' + ((e && e.message) ? e.message : e), 'error');
  }
}

function renderTicketViews() {
  const box = document.getElementById('tkSearch');
  if (box && !box.value) box.value = STATE.ticketQuery || '';
  const el = document.getElementById('tkViews');
  if (!el) return;
  const current = STATE.ticketView || 'open';
  el.innerHTML = TICKET_VIEWS.map(([key, label]) => {
    const on = key === current;
    return '<button class="btn btn-xs ' + (on ? 'btn-primary' : 'btn-secondary') + '" ' +
      'onclick="setTicketView(\'' + key + '\')">' + label + '</button>';
  }).join('');
}

function runTicketSearch() {
  const el = document.getElementById('tkSearch');
  STATE.ticketQuery = el ? el.value : '';
  switchTab('tickets');
}

function clearTicketSearch() {
  const el = document.getElementById('tkSearch');
  if (el) el.value = '';
  STATE.ticketQuery = '';
  switchTab('tickets');
}

function setTicketView(view) {
  STATE.ticketView = view;
  switchTab('tickets');
}

// What was promised, and how much of it is left. Colour is the whole point: amber means the deadline is
// close enough to act on, red means it has already passed. Shows the NEAREST promise still owed — the
// first reply until the ticket is answered, the resolution after that — so the second clock is not
// invisible once the first one is met. The admin console's ticket list speaks the same words
// (`slaPlaque`), so an operator and a customer reading the same ticket read the same sentence.
function ticketDueCell(t) {
  if (t.solved_at && !t.resolution_due) return '<span style="color:var(--text-muted)">solved</span>';
  const now = Date.now();
  const parse = s => { const v = s ? Date.parse(s) : NaN; return isNaN(v) ? null : v; };
  const span = ms => {
    const m = Math.round(ms / 60000);
    if (m < 1) return 'under a minute';
    if (m < 60) return m + 'm';
    const h = Math.floor(m / 60);
    if (h < 24) return h + 'h' + (m % 60 ? ' ' + (m % 60) + 'm' : '');
    return Math.floor(h / 24) + 'd' + (h % 24 ? ' ' + (h % 24) + 'h' : '');
  };
  const owed = (dueStr, metStr, label) => {
    const due = parse(dueStr);
    if (due === null || parse(metStr) !== null) return null;
    return { due, late: due < now, text: label + (due < now ? ' breached ' + span(now - due) + ' ago' : ' in ' + span(due - now)) };
  };
  const live = [
    owed(t.first_response_due, t.first_responded_at, 'reply'),
    owed(t.resolution_due, t.solved_at, 'resolve')
  ].filter(x => x !== null);
  if (!live.length) return '<span style="color:var(--text-muted)">' + (t.solved_at ? 'solved' : '—') + '</span>';
  live.sort((a, b) => a.due - b.due);
  const w = live[0];
  let colour = 'var(--text-muted)';
  if (w.late) colour = '#dc2626';
  else if (w.due - now <= 3600000) colour = '#d97706';
  // BOTH promises stay visible (2026-11-18): the column used to show only the nearest clock, so an
  // operator who met the first reply could not see how much of the resolution window was left, and
  // could not see the resolution deadline at all while the reply clock was still live.
  const rest = live.slice(1).map(x => x.text).join(' · ');
  return '<span style="color:' + colour + ';font-weight:600">' + w.text + '</span>'
    + (rest ? '<span style="color:var(--text-muted);font-weight:400"> · ' + rest + '</span>' : '');
}


// ── ASSIGN A TICKET TO A TEAMMATE (kanban B204) ────────────────────────────────────────────────
// The queue has always DISPLAYED who a ticket belongs to, but nothing in the console could SET it: the
// only writer was the shared inbox, so a hand-raised ticket stayed unassigned for ever and the column
// was decoration. The button carries the ticket id in a data attribute and one delegated listener does
// the work — no inline onclick with quoted ids, because a stray quote in that pattern has broken this
// console twice.
function tkAssignCell(t) {
  const who = (t.assigned_member && (t.assigned_member.name || t.assigned_member.email)) || '';
  if (!canManageTeam()) return escapeHtml(who || '—');
  return '<button class="btn btn-ghost btn-xs" data-tk-assign="' + escapeHtmlAttr(String(t.id)) + '" ' +
    'title="Assign this ticket to a teammate">' + (who ? escapeHtml(who) : 'Assign…') + '</button>';
}

document.addEventListener('click', function (ev) {
  const btn = ev.target && ev.target.closest ? ev.target.closest('[data-tk-assign]') : null;
  if (!btn) return;
  ev.preventDefault();
  tkAssign(btn.getAttribute('data-tk-assign'));
});

async function tkAssign(ticketId) {
  let members = [];
  try {
    const d = await API.get('/auth/team/members');
    members = (d && (d.members || d.team || d.users)) || [];
  } catch (e) {
    toast('Could not load the team list: ' + e.message, 'error');
    return;
  }
  const active = members.filter(function (m) { return m && m.is_active !== false; });
  if (!active.length) {
    toast('No teammates yet — invite someone under Settings, Team & Invites.', 'info');
    return;
  }
  const opts = active.map(function (m) {
    // roleLabel, not the raw enum: the picker used to read "Swift Admin · agency_admin".
    const label = (m.name || m.email || m.id) + (m.role ? ' · ' + roleLabel(m.role) : '');
    return '<option value="' + escapeHtmlAttr(String(m.id)) + '">' + escapeHtml(label) + '</option>';
  }).join('');
  showModal('Assign this ticket',
    '<p style="color:var(--text-secondary);font-size:13px;margin-bottom:12px">Pick the teammate who owns this conversation.</p>' +
    '<div class="form-group"><label>Teammate</label><select id="tkAssignSel">' + opts + '</select></div>' +
    '<label style="display:flex;gap:8px;align-items:center;font-size:13px;margin-top:10px">' +
      '<input type="checkbox" id="tkAssignClear"> Leave it unassigned</label>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="tkAssignSaveBtn">Assign</button>');
  const save = document.getElementById('tkAssignSaveBtn');
  if (save) save.onclick = function () { tkAssignSave(ticketId); };
}

async function tkAssignSave(ticketId) {
  const clear = document.getElementById('tkAssignClear');
  const sel = document.getElementById('tkAssignSel');
  // `assigned_to: null` means "not provided" on this route, so clearing needs its own flag — that is
  // how a ticket gets put BACK in the queue instead of staying assigned for ever.
  const body = (clear && clear.checked)
    ? { clear_assignee: true }
    : { assigned_to: (sel ? sel.value : null) };
  try {
    await API.call('PATCH', '/tickets/' + ticketId, body);
    closeModal();
    toast(body.assigned_to ? 'Ticket assigned' : 'Ticket left unassigned', 'success');
    switchTab('tickets');   // repaint from the server rather than guessing locally
  } catch (e) {
    toast('Could not assign: ' + e.message, 'error');
  }
}

// ── The report strip (David, 2026-11-14) ─────────────────────────────────────────────────────────
// Four questions: how fast did we answer, how fast did we finish, what is open, what is late. A median of
// nothing is shown as a dash, never as "0 min" — a desk nobody has asked anything would otherwise look
// perfect.
async function loadDeskReport() {
  const el = document.getElementById('tkReport');
  if (!el) return;
  try {
    const r = await API.get('/helpdesk/reports?days=30');
    const mins = v => (v == null ? '—' : (v < 90 ? Math.round(v) + ' min' : (v / 60).toFixed(1) + ' h'));
    const chip = (label, value, tone) =>
      '<div style="flex:1 1 130px;min-width:120px;border:1px solid var(--border);border-radius:10px;padding:10px 12px">' +
        '<div style="font-size:11px;text-transform:uppercase;letter-spacing:.04em;color:var(--text-muted)">' + label + '</div>' +
        '<div style="font-size:18px;font-weight:600;' + (tone ? 'color:' + tone : '') + '">' + value + '</div></div>';
    el.innerHTML =
      '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
        chip('New (30 days)', r.created) +
        chip('Solved (30 days)', r.solved) +
        chip('Open now', r.open_now) +
        chip('Waiting on us', r.unanswered_now, r.unanswered_now ? '#b45309' : '') +
        chip('Late now', r.breached_now, r.breached_now ? '#dc2626' : '') +
        chip('First reply', mins(r.first_response_median_mins)) +
        chip('First reply (9 in 10)', mins(r.first_response_p90_mins)) +
        chip('Resolution', mins(r.resolution_median_mins)) +
      '</div>' +
      (r.breached_now
        ? '<p style="font-size:12px;color:#dc2626;margin-top:6px">' + r.breached_now +
          ' ticket(s) are past the deadline somebody promised. They are in “Due soon”.</p>'
        : '');
  } catch (e) {
    el.innerHTML = '';
  }
}
// CS-22: the customer-facing 💬 My Support portal. The URL is built by the API from the tenant on
// the token (GET /api/tickets -> portal_url) and cached by the tickets tab loader, so no account
// id is ever hardcoded in this page.
function openMySupportPortal() {
  const open = url => window.open(url, '_blank', 'noopener');
  if (STATE.portalUrl) { open(STATE.portalUrl); return; }
  API.get('/tickets').then(d => {
    STATE.portalUrl = (d && d.portal_url) || '';
    if (!STATE.portalUrl) { toast('The portal link is unavailable right now', 'error'); return; }
    open(STATE.portalUrl);
  }).catch(e => toast('Could not open the client portal: ' + e.message, 'error'));
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['tickets'] = () => {
    return pageHeader('Support Tickets', 'Manage client support tickets',
      // CS-22: the customer-facing portal. The URL comes from the API (GET /api/tickets ->
      // portal_url), which builds it from the tenant on the token — nothing hardcoded here.
      // `data-keep-on-lock`: the intake is deliberately NOT plan-gated (the pane says so when the
      // list itself is locked), so this navigation control survives a plan-locked pane.
      '<button class="btn btn-secondary btn-sm" data-keep-on-lock="1" onclick="openMySupportPortal()">💬 My Support</button>' +
      '<button class="btn btn-primary btn-sm" onclick="showAddTicketModal()">+ New Ticket</button>') +
    '<div id="tkHeld" style="margin-bottom:10px"></div>' +
    '<div id="tkReport" style="margin-bottom:10px"></div>' +
    '<div style="display:flex;gap:8px;margin-bottom:10px">' +
      '<input id="tkSearch" type="search" placeholder="Search: ticket number, email, name or subject"' +
        ' style="flex:1;padding:9px 12px;border:1px solid var(--border);border-radius:9px;font:inherit"' +
        ' onkeydown="if(event.key===&#39;Enter&#39;){runTicketSearch()}">' +
      '<button class="btn btn-secondary btn-sm" onclick="runTicketSearch()">Search</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="clearTicketSearch()">Clear</button>' +
    '</div>' +
    '<div id="tkViews" style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px"></div>' +
    '<div id="ticketsTable"><div class="loading-wrap"><div class="spinner"></div> Loading tickets...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['tickets'] = async () => {
    // A ticket queue still works when mail does not, so this WARNS: replies from the shared inbox and the
    // customer's own email thread are what inbound setup buys, and it is said on the page rather than
    // discovered later (David, 2026-11-20).
    try {
      const tkReady = await loadMailReadiness();
      const tkBanner = mailLaneBanner(tkReady, 'inbox', 'Replying to clients from the shared inbox needs inbound mail set up.');
      const tkPanel = document.getElementById('tabPanels');
      if (tkBanner && tkPanel) tkPanel.insertAdjacentHTML('afterbegin', tkBanner);
    } catch (e) {}
    const ticketsTableEl = document.getElementById('ticketsTable');
    if (!ticketsTableEl) return;
    try {
      // CS-22: the API answers {tickets, count} — `Array.isArray` on that is false, which is why
      // this tab always said "No support tickets" no matter what the customer had raised.
      // The view is a saved predicate on the server (GET /api/tickets?view=...), not a client-side
      // filter: "due soon" and "mine" depend on clocks and on who is asking, and neither belongs in
      // the browser where it can disagree with the queue.
      loadDeskReport();
      // A search looks across the whole account, not inside the current view: "where is ticket 42" has one
      // answer and the view you happen to be looking at cannot change it.
      const searching = (STATE.ticketQuery || '').trim();
      const resp = searching
        ? await API.get('/tickets?view=all&limit=100&q=' + encodeURIComponent(searching))
        : await API.get('/tickets?view=' + encodeURIComponent(STATE.ticketView || 'open'));
      if (resp && resp.portal_url) STATE.portalUrl = resp.portal_url;   // CS-22
      const tickets = Array.isArray(resp) ? resp : ((resp && resp.tickets) || []);
      let rows = [];
      if (Array.isArray(tickets)) {
        rows = tickets.slice(0, 50).map(t => [
          (t.number ? '<code style="opacity:.7">#' + escapeHtml(String(t.number)) + '</code> ' : '') +
            escapeHtml(t.subject || t.title || '—'),
          `<span class="badge ${t.status==='open'?'badge-error':t.status==='in_progress'?'badge-warning':'badge-success'}">${escapeHtml(t.status||'open')}</span>`,
          escapeHtml(t.priority || 'medium'),
          escapeHtml(t.contact_name || t.contact_email || t.requester || '—'),
          // The SAME assignment the shared inbox writes (kanban t_5f314e9a): one conversation, two
          // views. A ticket raised by hand has no conversation behind it, so it shows nobody.
          tkAssignCell(t),
          ticketDueCell(t),
          escapeHtml(t.created_at ? new Date(t.created_at).toLocaleDateString() : '—'),
          `<button class="btn btn-ghost btn-xs" onclick="openTicket('${t.id}')">View</button>`
        ]);
      }
      renderTicketViews();
      // WHAT THE BOT TRAPS HELD (David 2026-01-01): the count and the list, with "Not spam" on each
      // row. A held message was stored but stayed quiet, so this is the one place a person can see
      // it and say it is a real lead — the button clears the hold and routes the ticket like any other.
      let held = { count: 0, held: [] };
      try { held = await API.get('/tickets/spam-held'); } catch (e) {}
      renderHeldPanel(held);
      ticketsTableEl.innerHTML = dataTable(
        ['Subject','Status','Priority','Contact','Assigned to','Due','Created',''], rows,
        (STATE.ticketQuery || '').trim()
          ? 'Nothing matches “' + (STATE.ticketQuery || '').replace(/[<>&]/g, '') + '”.'
          : STATE.ticketView === 'due'
            ? 'Nothing is due in the next four hours.'
            : 'No tickets in this view.'
      );
    } catch(e) {
      ticketsTableEl.innerHTML = (e && e.planGate)
        ? `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">\u{1F512} ${escapeHtml(e.planMessage || 'Support tickets is not available on your current plan. Upgrade to access it.')}</p><p style="color:var(--text-secondary);margin-top:10px">Requests your clients submit through the 💬 My Support portal or the embed widget are still accepted and stored while you are on this plan — the intake is not plan-gated — and they appear in this list as soon as the plan includes Support tickets.</p><div style="display:flex;gap:10px;align-items:center;margin-top:14px;flex-wrap:wrap"><button type="button" class="btn btn-primary btn-sm" onclick="switchTab('billing')">See plans</button><span style="font-size:13px;color:var(--text-secondary)">Every plan and its price are on the Billing screen, and a request from there reaches our team.</span></div></div></div>`
        : `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('your support tickets'))}</p></div></div>`;
    }
  };
