/* CoreSwift ADMIN console module: tasks
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

// ── TASKS (kanban t_97689541) ───────────────────────────────────────────────────────────────────
// The workspace's own task list. GET /api/tasks answers {tasks:[{...contact_name, contact_score,
// trigger_score}], open_count, overdue_count, generated_count}; POST /api/tasks adds one by hand;
// POST /api/tasks/:id/complete and /reopen move it; DELETE /api/tasks/:id removes it. The card at the
// top is the HOT-LEAD BAR (GET|PUT /api/scoring/lead-tasks): when a contact's score crosses it the
// scoring engine writes exactly one task, linked to the lead and stamped with the score that raised
// it — so a hot lead is a job instead of a number somebody has to notice.
const TASKS_STATE = { status: 'open' };

TAB_RENDERERS['tasks'] = function tasksRenderer() {
  const filters = ['open', 'done', 'all'].map(function (s) {
    const on = TASKS_STATE.status === s;
    return '<button class="btn btn-sm ' + (on ? 'btn-primary' : 'btn-ghost') + '" ' +
      'data-ops="task-filter-' + s + '" onclick="setTaskFilter(\'' + s + '\')">' +
      (s === 'open' ? 'Open' : (s === 'done' ? 'Done' : 'All')) + '</button>';
  }).join(' ');
  return pageHeader('Tasks',
    'Follow-ups this workspace owes — the ones the score engine raised, and the ones you add yourself',
    '<button class="btn btn-secondary btn-sm" onclick="loadTasksTab()">\uD83D\uDD04 Reload</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="showAddTaskModal()">+ New task</button>') +
    '<div style="margin-bottom:12px">' + filters + '</div>' +
    card('Hot-lead follow-ups', '<div id="leadTaskBar"><div class="loading-wrap">' +
      '<div class="spinner"></div> Loading the hot-lead bar...</div></div>') +
    '<br>' +
    '<div id="tasksTable"><div class="loading-wrap"><div class="spinner"></div> Loading tasks...</div></div>';
};

TAB_LOADERS['tasks'] = function () { loadTasksTab(); };

function setTaskFilter(status) {
  // switchTab re-runs the renderer AND the loader, so the pressed filter is the one painted.
  TASKS_STATE.status = status;
  switchTab('tasks');
}

function taskTile(label, value, accent) {
  const shown = (typeof value === 'number' && isFinite(value)) ? value : '\u2014';
  return '<div style="flex:1;min-width:150px;background:var(--bg-card);border:1px solid var(--border);' +
    'border-radius:10px;padding:12px 16px"><div style="font-size:12px;color:var(--text-muted);' +
    'text-transform:uppercase;letter-spacing:.04em">' + escapeHtml(label) + '</div>' +
    '<div style="font-size:22px;font-weight:700' + (accent ? ';color:var(--error)' : '') + '">' +
    escapeHtml(String(shown)) + '</div></div>';
}

async function loadTasksTab() {
  const el = document.getElementById('tasksTable');
  if (el) {
    try {
      const r = await API.get('/tasks?status=' + encodeURIComponent(TASKS_STATE.status) + '&limit=200');
      const rows = (r && Array.isArray(r.tasks)) ? r.tasks : [];
      const today = new Date().toISOString().slice(0, 10);
      const tiles = '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:14px">' +
        taskTile('Open', r && r.open_count, false) +
        taskTile('Overdue', r && r.overdue_count, !!(r && r.overdue_count > 0)) +
        taskTile('Raised by scoring', r && r.generated_count, false) + '</div>';
      if (!rows.length) {
        el.innerHTML = tiles + '<div class="empty-state"><div class="empty-icon">\u2705</div>' +
          '<h3>Nothing here</h3><p>' + (TASKS_STATE.status === 'open'
            ? 'Nothing is owed right now. A task appears the moment a lead crosses the hot-lead bar above, or when you add one.'
            : 'No task in this filter yet.') + '</p></div>';
        return;
      }
      const body = rows.map(function (t) {
        const title = escapeHtml(t.title || '');
        const notes = t.notes ? '<div class="config-desc">' + escapeHtml(String(t.notes).split('\n')[0]) + '</div>' : '';
        const lead = t.contact_id
          ? escapeHtml(t.contact_name || t.contact_email || 'linked lead') +
            (typeof t.contact_score === 'number' ? ' <span class="badge badge-success">score ' + t.contact_score + '</span>' : '')
          : '<span style="color:var(--text-muted)">\u2014</span>';
        let due = '\u2014';
        if (t.due_date) {
          due = escapeHtml(String(t.due_date));
          if (t.status === 'open' && String(t.due_date) < today) due += ' <span class="badge badge-error">overdue</span>';
        }
        const source = t.source === 'score_threshold'
          ? '<span class="badge badge-warning">lead score' + (typeof t.trigger_score === 'number' ? ' ' + t.trigger_score : '') + '</span>'
          : '<span class="badge badge-muted">manual</span>';
        const state = t.status === 'done' ? '<span class="badge badge-success">done</span>' : '<span class="badge badge-muted">open</span>';
        const action = t.status === 'done'
          ? '<button class="btn btn-ghost btn-xs" data-ops="task-reopen" onclick="reopenTask(\'' + escapeHtmlAttr(t.id) + '\')">Re-open</button>'
          : '<button class="btn btn-primary btn-xs" data-ops="task-complete" onclick="completeTask(\'' + escapeHtmlAttr(t.id) + '\')">Done</button>';
        const remove = ' <button class="btn btn-ghost btn-xs" data-ops="task-delete" onclick="deleteTask(\'' + escapeHtmlAttr(t.id) + '\')">\u2715</button>';
        return [title + notes, lead, due, source, state, action + remove];
      });
      el.innerHTML = tiles + dataTable(['Task', 'Lead', 'Due', 'Source', 'Status', ''], body,
        'No task in this filter yet.');
    } catch (e) {
      el.innerHTML = '<p style="color:var(--error)">Could not load the task list: ' +
        escapeHtml(planGateText(e)) + '</p>';
    }
  }
  loadLeadTaskBar();
}

async function loadLeadTaskBar() {
  const el = document.getElementById('leadTaskBar');
  if (!el) return;
  try {
    const r = await API.get('/scoring/lead-tasks');
    const s = (r && r.settings) || {};
    const total = (r && r.generated_total) || 0;
    const openN = (r && r.generated_open) || 0;
    el.innerHTML = '<p style="color:var(--text-secondary);margin:0 0 12px">When a contact\'s score ' +
      'reaches this bar the scoring engine creates ONE follow-up task, linked to the lead and stamped ' +
      'with the score that raised it. This workspace has raised <b>' + escapeHtml(String(total)) +
      '</b> task' + (total === 1 ? '' : 's') + ' this way, <b>' + escapeHtml(String(openN)) + '</b> still open.</p>' +
      '<div style="display:flex;gap:16px;flex-wrap:wrap;align-items:flex-end">' +
        '<div class="form-group" style="margin:0"><label>Create tasks automatically</label>' +
          '<select id="ltEnabled"><option value="true"' + (s.enabled !== false ? ' selected' : '') + '>Yes</option>' +
          '<option value="false"' + (s.enabled === false ? ' selected' : '') + '>No</option></select></div>' +
        '<div class="form-group" style="margin:0"><label>Score that raises a task</label>' +
          '<input type="number" id="ltThreshold" min="1" max="100" style="width:110px" value="' +
          escapeHtmlAttr(String(typeof s.threshold === 'number' ? s.threshold : 70)) + '"></div>' +
        '<div class="form-group" style="margin:0"><label>Due in (days)</label>' +
          '<input type="number" id="ltDue" min="0" max="30" style="width:110px" value="' +
          escapeHtmlAttr(String(typeof s.due_in_days === 'number' ? s.due_in_days : 1)) + '"></div>' +
        '<button class="btn btn-primary btn-sm" id="ltSave" data-ops="lead-task-save" onclick="saveLeadTaskBar()">Save</button>' +
      '</div>' +
      '<p class="config-desc" style="margin:10px 0 0">The engine\'s own bands: interested up to 39, ' +
      'qualified 40\u201369, hot 70\u201389, sold 90 and above. The default bar is 70, the start of hot.</p>';
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error)">Could not read the hot-lead bar: ' +
      escapeHtml(planGateText(e)) + '</p>';
  }
}

async function saveLeadTaskBar() {
  const btn = document.getElementById('ltSave');
  const enabled = ((document.getElementById('ltEnabled') || {}).value || 'true') === 'true';
  const threshold = parseInt(((document.getElementById('ltThreshold') || {}).value || ''), 10);
  const due = parseInt(((document.getElementById('ltDue') || {}).value || ''), 10);
  if (!isFinite(threshold) || threshold < 1 || threshold > 100) { toast('The score must be between 1 and 100', 'error'); return; }
  if (!isFinite(due) || due < 0 || due > 30) { toast('The due-in days must be between 0 and 30', 'error'); return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Saving...'; }
  try {
    await API.put('/scoring/lead-tasks', { enabled: enabled, threshold: threshold, due_in_days: due });
    toast('Hot-lead bar saved', 'success');
    await loadLeadTaskBar();
  } catch (e) {
    toast('Could not save the bar: ' + planGateText(e), 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Save'; }
  }
}

async function completeTask(id) {
  try {
    await API.post('/tasks/' + encodeURIComponent(id) + '/complete', {});
    toast('Task done', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not complete that task: ' + planGateText(e), 'error'); }
}

async function reopenTask(id) {
  try {
    await API.post('/tasks/' + encodeURIComponent(id) + '/reopen', {});
    toast('Task re-opened', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not re-open that task: ' + planGateText(e), 'error'); }
}

async function deleteTask(id) {
  if (!confirm('Delete this task? It is removed from the list; the lead and its score are untouched.')) return;
  try {
    await API.del('/tasks/' + encodeURIComponent(id));
    toast('Task deleted', 'success');
    loadTasksTab();
  } catch (e) { toast('Could not delete that task: ' + planGateText(e), 'error'); }
}

function showAddTaskModal() {
  showModal('New task',
    '<div class="form-group"><label>What needs doing</label>' +
      '<input type="text" id="ntTitle" placeholder="Call about the quote" maxlength="200"></div>' +
    '<div class="form-group"><label>Due date</label><input type="date" id="ntDue"></div>' +
    '<div class="form-group"><label>Lead (optional)</label>' +
      '<select id="ntContact"><option value="">No lead</option></select>' +
      '<div class="config-desc">Links the task to a contact so the follow-up sits beside the lead.</div></div>' +
    '<div class="form-group"><label>Notes (optional)</label><textarea id="ntNotes" rows="3" maxlength="4000"></textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="ntSave" onclick="createTaskFromModal()">Add task</button>');
  // The lead picker is the workspace's own contacts, newest first — the same route the Contacts tab
  // lists from. A failure leaves "No lead" and does not block adding the task.
  API.get('/contacts?per_page=200').then(function (r) {
    const sel = document.getElementById('ntContact');
    if (!sel) return;
    const list = (r && Array.isArray(r.contacts)) ? r.contacts : [];
    sel.innerHTML = '<option value="">No lead</option>' + list.map(function (c) {
      const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || 'Contact';
      return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(name) +
        (c.email ? ' \u2014 ' + escapeHtml(c.email) : '') + '</option>';
    }).join('');
  }).catch(function () {});
}

async function createTaskFromModal() {
  const title = ((document.getElementById('ntTitle') || {}).value || '').trim();
  const due = ((document.getElementById('ntDue') || {}).value || '').trim();
  const contact = ((document.getElementById('ntContact') || {}).value || '').trim();
  const notes = ((document.getElementById('ntNotes') || {}).value || '').trim();
  if (!title) { toast('A title is required', 'error'); return; }
  const btn = document.getElementById('ntSave');
  if (btn) { btn.disabled = true; btn.textContent = 'Adding...'; }
  try {
    const body = { title: title };
    if (due) body.due_date = due;
    if (contact) body.contact_id = contact;
    if (notes) body.notes = notes;
    await API.post('/tasks', body);
    closeModal();
    toast('Task added', 'success');
    loadTasksTab();
  } catch (e) {
    toast('Could not add that task: ' + planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Add task'; }
  }
}

window.appGuidePages = {
  'media': { title: "Media", desc: "Account-level images stored once per workspace: the branding logo, email images and avatars. Publish an image for a stable public link you can paste into email templates and pages, or keep it as a draft only this workspace can preview. Use as account logo or Use as avatar points that surface at the image; Replace image swaps the bytes in place so every page, email and avatar using the link shows the new picture.", actions: ["Upload an image and give it a name and purpose", "Tick Published and Save when its public link should work on pages and in email", "Use as account logo or Use as avatar to point that surface at a published image", "Replace image to update every surface that uses the link", "Copy link for an email template or page, or Delete an image you no longer need"] },
  'tasks': { title: 'Tasks', desc: 'Follow-ups this workspace owes: the ones the score engine raised when a lead crossed the hot-lead bar, and the ones you add yourself. Soonest due first.', actions: ['See what is owed and what is overdue', 'Mark a task done or re-open it', 'Set the score a lead must reach before a follow-up task is created'] },
  dashboard: { title: 'Dashboard', desc: 'Your CRM at a glance — contacts, companies, deals and activity for this workspace. When a platform operator opens this console and nobody can actually be charged (no plan\'s payment page opens, and this app has no card checkout of its own), a red "Buyers cannot pay" card sits above the figures with the button that opens Plans & Billing.', actions: ['Add contacts from the Contacts tab', 'Work deals in Pipelines & Deals', 'Watch new leads arrive in Contacts', 'If Buyers cannot pay is showing, press Open Plans & Billing'] },
  contacts: { title: 'Contacts', desc: 'Every person in your CRM, with the tags and lists they belong to.', actions: ['+ Add Contact to create one', 'Search to filter the list', 'Open a contact to see its timeline'] },
  duplicates: { title: 'Possible Duplicates', desc: 'Contacts that share a phone number or a full name \u2014 the same person captured twice. Read-only here: merge two records from the workspace\u2019s Contacts \u2192 Duplicates screen, which folds the record you do not keep into the one you do.', actions: ['Open Contacts \u2192 Duplicates in the workspace console to merge two records', 'Fix the capture source so the duplicate stops being created', 'Is this person already here? Use the lookup on the same screen before adding a record'] },
  companies: { title: 'Companies', desc: 'The organisations your contacts belong to.', actions: ['Add a company and attach contacts to it'] },
  pipelines: { title: 'Pipelines & Deals', desc: 'Your sales stages and the deals moving through them.', actions: ['Add a deal to a stage', 'Drag/advance a deal as it progresses'] },
  campaigns: { title: 'Campaigns', desc: 'Email campaigns sent to your lists, with their send status.', actions: ['Create a campaign and choose a list', 'Send or schedule it'] },
  lists: { title: 'Lists', desc: 'Static sets of contacts you can send to or segment.', actions: ['Build a list and add contacts'] },
  analytics: { title: 'Analytics', desc: 'Open and click performance across your campaigns and links.', actions: ['Check a campaign\u2019s opens and clicks'] },
  rules: { title: 'Rules', desc: 'Automation rules that act when a contact or deal changes.', actions: ['Create a trigger and the action it fires'] },
  tags: { title: 'Tags', desc: 'The tags you apply to contacts. Some tags drive behaviour in OTHER apps — a tag here can create a free account in a sister app.', actions: ['Create a tag', 'Apply tags from a contact'] },
  'lead-scoring': { title: 'Lead Scoring', desc: 'Scores that rank contacts by how sales-ready they are.', actions: ['Set the scoring rules per field and action'] },
  'email-templates': { title: 'Email Templates', desc: 'Reusable email bodies, with merge fields for the contact.', actions: ['Create a template and insert merge fields'] },
  messages: { title: 'Messages', desc: 'One-to-one messages exchanged with contacts.', actions: ['Start a conversation from a contact'] },
  notifications: { title: 'Notifications', desc: 'Alerts for activity that needs your attention.', actions: ['Review and clear notifications'] },
  telnyx: { title: 'Telnyx SMS/Voice', desc: 'Your SMS and voice line for texting and calling contacts.', actions: ['Connect your Telnyx number', 'Text a contact from its record'] },
  'comm-log': { title: 'Communications Log', desc: 'Every message this account has sent, newest first, with the reason under any that failed.', actions: ['Open a message to read the body and the provider\'s own failure reason', 'Press Retry on a failed email to reset its attempts and send it again', 'Withheld addresses cannot receive mail and are never re-queued'] },
  'plan-requests': { title: 'Plan Requests', desc: 'Every workspace asking for a plan \u2014 filed at signup or from the customer console \u2014 in one cross-tenant queue with the plan it asked for. The row also shows what that plan costs a month and the plan the workspace is on now, so an upgrade and a request for a tier the account has already reached read differently before you press anything. The three states are Open, Contacted and Closed; closing one changes only the request, never the workspace\u2019s plan.', actions: ['Press Contacted once a person has spoken to the customer', 'Press Seat this plan to switch the workspace onto the asked tier and close the request \u2014 a workspace already at or above it is closed without any plan change', 'A row without a workspace is a signup that asked before its account existed \u2014 Create their workspace mints one and emails the sign-in'] },
  'test-rows': { title: 'Test Rows', desc: 'Rows that prove from themselves that they are test rows: a non-routable address (example.com, .invalid, .test, .local), a machine identity (probe-, canary-, verify-, zz- naming, or a workspace stamped as a probe harness), or a workspace whose only users are machine addresses. The scan removes nothing. Tier A and B rows are selectable; tier C rows are reported only, because a name shape is not proof. A workspace where a person signs in, a portfolio company, a delivery sink and a standing fixture are refused by the server and shown with its own sentence.', actions: ['Press Scan and read the counts before selecting anything', 'Select the rows, type DELETE TEST ROWS, then press the button', 'Check the audit record named in the result if a removal is ever questioned'] },
  tickets: { title: 'Support Tickets', desc: 'Inbound support requests and their status. Only mail a person wrote opens a ticket: DMARC/bounce reports, no-reply and marketing mail stay in the inbox and can be promoted by hand.', actions: ['Open a ticket and reply', 'Change its status', 'Save a reply you send often under Saved answers, then insert it into any ticket'] },
  inbox: { title: 'Private Email', desc: 'The platform view of private email: every customer brings their own domain, and sending and receiving are TWO separate choices: Mailgun or any SMTP service (Amazon SES, SendGrid, Postmark, Google Workspace) for sending, Mailgun or SendGrid for receiving \u2014 so no customer mail passes through a CoreSwift domain. The two keys are the customer\u2019s: the API key sends (Mailgun \u2192 Settings \u2192 API Keys \u2192 Private API key) and the webhook signing key receives (Mailgun \u2192 Send \u2192 Domains \u2192 the domain \u2192 Webhook signing key); without the second the domain is send-only. Catch-all is sold by the plan and checked when mail arrives \u2014 Professional ($79) and upward here \u2014 so a downgraded workspace shows \u201coff \u2014 not on your plan\u201d while its switch is remembered. Seats: Free 1, Starter 3, Pro 5 (not on sale), Professional 15, Enterprise 20, Agency 100. Storage \u2014 never a clock \u2014 is the bound: 2 GB on Free up to 250 GB on Agency, with one email per rung at 50, 75 and 99 per cent per month. After 30 days from the first verified mailbox the address still receives and stops sending; nothing is deleted and a plan move restores sending on the next request.', actions: ['Read a customer\u2019s limits, overrides and catch-all state on Private Email Admin', 'A bounce on an unknown address is the plan, not the domain: check sells_catch_all and catch_all_domains_off_plan', 'A domain reading Needs attention means Mailgun refused the key \u2014 nothing else in the app is affected', 'Trial expiry is receive-only, not deletion \u2014 Upgrade CRM restores sending (the $1 Keep-inbox line is not on sale yet)'] },
  calendar: { title: 'Calendar', desc: 'Booking calendars for this workspace and the Google Calendar each one mirrors into. The card at the top is the public address every workspace gets automatically, with the name in front of the domain, the optional custom domain and its live verified / waiting-for-DNS state. An address another workspace already holds is refused by the database, and the system address keeps answering when a custom domain is added or removed. Each calendar is also its own page under the account address, and the owner can give one calendar its own subdomain (the account then becomes the first path segment); a name another workspace or calendar already holds is refused with a plain sentence plus a suggested free name.', actions: ['Read the public calendar address and its custom-domain state', 'Check a custom domain once its CNAME is in place', 'Open or create the booking calendars below'] },
  bookings: { title: 'Bookings', desc: 'Appointments booked through your public booking links.', actions: ['Share a booking link', 'Review upcoming bookings'] },
  'ai-assistant': { title: 'AI Assistant', desc: 'Ranks your contacts by lead score, account health and inactivity, and answers per contact: churn risk, win probability, the best time to write, the suggested channel and a drafted follow-up — all from this workspace\'s own data.', actions: ['Press "Re-score contacts" to rank who to call first', 'Pick Risk, Win %, Timing, Channel or Draft on a row', 'Type a goal under Recommend a campaign and read the plan'] },
  'tracked-links': { title: 'Tracked Links', desc: 'Links whose clicks are counted, for campaigns and outreach.', actions: ['Create a tracked link and use it in an email'] },
  checklists: { title: 'Checklists', desc: 'Step lists attached to contacts or deals, so a process is followed.', actions: ['Create a checklist and attach it'] },
  'round-robin': { title: 'Round Robin', desc: 'Distributes new leads evenly across your team.', actions: ['Choose the team and the rotation'] },
  profile: { title: 'Profile', desc: 'Your own name, company, password and picture.', actions: ['Update your name and company and save', 'Upload a picture (PNG/JPEG/GIF/WebP, up to 2 MB)', 'Change your password (your current one is required)'] },
  'email-branding': { title: 'Email Branding', desc: 'Your logo and display name on every transactional email this account sends. Leave it blank and mail keeps the CoreSwift look.', actions: ['Upload a logo (PNG/JPEG/GIF/WebP, up to 2 MB)', 'Set a brand name and colour, then save', 'Press “Email it to me” to have the exact message sent to your own inbox'] },
  'do-not-mail': { title: 'Do not mail', desc: 'The addresses this workspace must never email again — from an unsubscribe click, a hard bounce or a spam complaint reported by the mail provider, or a request you took by phone. Every send on the account consults this list first, so an address here is skipped by campaign mail, notices and account mail alike. Lifting an address lets future mail through again; nothing already sent is recalled.', actions: ['Add an address that asked by phone, with an optional reason', 'Read why and when each address was added', 'Press Allow again to lift one', 'Download the whole list, or just the addresses, as a CSV'] },
  integrations: { title: 'Integration Center', desc: 'Connect the services this workspace uses, each with your own provider key (BYOK). The API keys card issues every key with a role: read + write, read + write with no delete, or read-only.', actions: ['Paste a provider key and save', 'Email integrations drive the mail you send'] },
  portfolio: { title: 'Portfolio Companies', desc: 'Advisory portfolios — one parent whose companies are managed together. Sync New Company gives a company its own workspace and owner login and emails the login details to the owner; a record with no account behind it is converted by the same press, and a second press only refreshes the details.', actions: ['Add a portfolio and its companies', 'Press 🔄 Sync New Company — the owner receives the login by email', 'Pick the plan the new account is seated on'] },
  tenants: { title: 'Users', desc: 'Every workspace on the platform, with a per-row checkbox, a Select probes picker and Delete selected to retire junk workspaces (the server refuses a protected row and shows why). This is the workspace list, not an invite screen: people join an account through that account\u2019s own Team & Invites. Each row also names the plan that account is actually on, read from the same entitlement check the plan card uses \u2014 "no plan row" means the workspace has no active plan and the every-module default applies, never that it is on a paid tier. The chips above the table count how many workspaces sit on each plan; pressing one shows only those workspaces, and All workspaces shows the full list again.', actions: ['Tick the workspaces to retire, or press Select probes to tick every probe/test workspace at once', 'Press a plan chip (All workspaces, Free, Agency, no plan row) to show only those workspaces', 'Read the Plan column to see each workspace\u2019s real tier \u2014 an account with no plan row is called out rather than guessed', 'Delete selected removes them with their data', 'Press Resend sign-in on a row to send that workspace\u2019s owner a fresh sign-in email (the same reset mail the sign-in page sends, and it replaces any older link)', 'To add a person, open the tenant console\u2019s Team & Invites for that account'] },
  users: { title: 'Users', desc: 'Read-only list of the people on the platform and the workspace each belongs to. No screen here invites anybody.', actions: ['Look up a person and the workspace they belong to', 'Add somebody in the tenant console under Team & Invites'] },
  billing: { title: 'Billing & Plans', desc: 'The plan catalogue as a customer sees it: every tier with its price and features, read-only. Nothing on this screen edits a plan or moves an account \u2014 a tier\u2019s modules and features are switched in Modules & Plans, and an account is put on a plan in Modules & Plans \u2192 Per-tenant plan & overrides with Assign plan.', actions: ['Read a tier\u2019s price and features', 'Switch a module or feature on or off in Modules & Plans', 'Move an account onto a plan in Modules & Plans \u2192 Per-tenant plan & overrides'] },
  widgets: { title: 'Widgets', desc: 'Embeddable widgets the platform serves.', actions: ['Configure a widget'] },
  'native-apps': { title: 'Native Apps', desc: 'The mobile/native clients connected to this platform.', actions: ['Review the connected apps'] },
  'audit-log': { title: 'Audit Log', desc: 'A record of who changed what, for compliance.', actions: ['Filter by actor or date'] },
  monitoring: { title: 'Monitoring', desc: 'Platform health and the checks that watch it.', actions: ['Watch for failing checks'] },
  'telnyx-admin': { title: 'Telnyx Admin', desc: 'The platform-level Telnyx transport behind SMS and voice.', actions: ['Set the platform Telnyx credential'] },
  'email-admin': { title: 'Private Email Admin', desc: 'Platform administration of the private-email feature.', actions: ['Manage domains and mailboxes'] },
  'system-email': { title: 'System Email', desc: 'The platform mail transport — the provider and credential every workspace without its own sending identity falls back to.', actions: ['Set the provider and credential', 'Send a test'] },
  provisioning: { title: 'Tag Provisioning', desc: 'Lets a tag applied in a sister app mint a free account here, on the plan you choose.', actions: ['Turn the switch on', 'Choose the entry plan'] },
  'features-plans': { title: 'Modules & Plans', desc: 'Which modules each plan includes, as a matrix.', actions: ['Tick a module for a plan'] },
  'training-admin': { title: 'Training library', desc: 'The private video store behind every customer Training tab. The screen reads the bucket itself, shows which files are already in the catalogue and which are not, and turns an object into a lesson with one press — the object key always comes from the bucket listing, never typed. A lesson whose file is missing from the bucket is named at the top, because a customer would see it in their list and the play would fail. Retiring a lesson is Published unticked: the row and every customer progress row stay.', actions: ['Press Refresh to read the bucket', 'Type a lesson title and length for a file that is waiting, then press Add lesson', 'Edit a lesson\u2019s title, description, length or order and press Save', 'Untick Published to hide a lesson without deleting anyone\u2019s progress', 'Read the top card when a lesson\u2019s file is not in the bucket, and upload the file or retire the row'] },
  'how-customers-pay': { title: 'How Customers Pay', desc: 'The words a buyer sees when they ask for a paid plan. This install has no card checkout, so these directions are how money reaches you — write them once and they appear on the public pricing page and on the plan screen inside the app. Empty means nothing is shown.', actions: ['Write how you take payment, then press Save', 'Leave it empty to switch the message off everywhere'] },
  configuration: { title: 'Configuration', desc: 'Platform settings for running the service.', actions: ['Change a setting and save'] }
};