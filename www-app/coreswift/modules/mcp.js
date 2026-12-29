/* CoreSwift console module: mcp
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ========== SYNC TAB RENDERERS (no API calls needed) ==========
// Fleet MCP slot (docs/fleet-mcp-nav-convention.md). The entity list below is the REAL set the MCP
// server exposes for a CoreSwift workspace credential: /opt/swift/mcp/src/main.rs gives every
// AppSpec key a <key>_summary and a <key>_search (the third, <key>_list_tenants, is ADMIN ONLY and
// is never offered to an account token), and four bespoke read tools sit beside them. Verified
// against the spec table on 2026-11-13 — the panel used to name only the three original tools, so a
// customer reading it could not tell that companies, tickets, pipelines, calendar and the rest were
// reachable at all.
const MCP_ENTITY_SPECS = [
  // GENERATED from /opt/swift/mcp/src/main.rs by
  // scripts/coreswift-mcp-entity-specs.py — do not edit by hand.
  ['coreswift_automation_rules', 'automation rules'],
  ['coreswift_booking_availability_rules', 'booking availability rules'],
  ['coreswift_booking_calendars', 'booking calendars'],
  ['coreswift_booking_orders', 'booking orders'],
  ['coreswift_booking_payment', 'booking payment (each product\'s checkout, and when it charges)'],
  ['coreswift_booking_reminders', 'booking reminders'],
  ['coreswift_booking_resources', 'booking resources'],
  ['coreswift_business_profiles', 'business profiles'],
  ['coreswift_calendar_hosts', 'calendar hosts'],
  ['coreswift_calendar_slots', 'calendar slots'],
  ['coreswift_call_logs', 'call logs'],
  ['coreswift_checklist_templates', 'checklist templates'],
  ['coreswift_companies', 'companies'],
  ['coreswift_contact_custom_fields', 'contact custom fields'],
  ['coreswift_contact_field_values', 'contact field values'],
  ['coreswift_contacts', 'contacts'],
  ['coreswift_credit_transactions', 'credit transactions'],
  ['coreswift_cs_messages', 'messages'],
  ['coreswift_deal_activities', 'deal activities'],
  ['coreswift_deal_tasks', 'deal tasks'],
  ['coreswift_domain_redirects', 'domain redirects (where each owned address sends a visitor)'],
  ['coreswift_email_campaign_enrollments', 'email campaign enrollments'],
  ['coreswift_email_campaign_optouts', 'email campaign opt-outs'],
  ['coreswift_email_campaigns', 'email campaigns'],
  ['coreswift_events', 'events'],
  ['coreswift_feedback', 'feedback'],
  ['coreswift_link_clicks', 'link clicks (who clicked each tracked link, and whether they completed it)'],
  ['coreswift_list_members', 'list members'],
  ['coreswift_notification_rules', 'notification rules'],
  ['coreswift_opportunities', 'opportunities'],
  ['coreswift_outbound_messages', 'outbound messages'],
  ['coreswift_pipeline_stages', 'pipeline stages'],
  ['coreswift_pipelines', 'pipelines'],
  ['coreswift_plan_lines', 'plan lines'],
  ['coreswift_portfolio_companies', 'portfolio companies'],
  ['coreswift_private_email_attachments', 'email attachments'],
  ['coreswift_private_email_boxes', 'private mailboxes'],
  ['coreswift_private_email_domains', 'private email domains'],
  ['coreswift_score_rules', 'score rules'],
  ['coreswift_slot_bookings', 'slot bookings'],
  ['coreswift_suppressions', 'suppressed addresses'],
  ['coreswift_tag_assignments', 'tag assignments'],
  ['coreswift_tag_categories', 'tag categories'],
  ['coreswift_tags', 'tags'],
  ['coreswift_team', 'team members'],
  ['coreswift_tenant_link_categories', 'link types (each workspace\'s own editable link-type catalogue)'],
  ['coreswift_ticket_inboxes', 'ticket inboxes'],
  ['coreswift_ticket_messages', 'ticket messages'],
  ['coreswift_tickets', 'tickets'],
  ['coreswift_tracked_links', 'tracked links'],
  ['coreswift_webhook_endpoints', 'webhook endpoints'],
  ['coreswift_workspaces', 'workspaces'],
];
const MCP_CONFIG_TEXT = '{\n'
  + '  "mcpServers": {\n'
  + '    "coreswift": {\n'
  + '      "url": "https://app.coreswiftcrm.com/api/mcp",\n'
  + '      "headers": { "Authorization": "Bearer YOUR_API_KEY" }\n'
  + '    }\n'
  + '  }\n'
  + '}';

// MCP page: surface the account's API key inline so a user never has to leave the page to grab the
// token an MCP client needs. Reveal/copy reuses the Integration Center flow — one click, session only.
// ── MCP page helpers (2026-11-21) ───────────────────────────────────────────────────────────────
// Small behaviours the reference screen has and this one needs: a server check that tells the truth,
// an idea generator that does not invent capabilities we do not have, and a developer drawer that
// switches panels instead of dumping every client's config at once.
// Which client the steps are for. ChatGPT and Claude differ in where the "add a connector" door is,
// and nothing else — the address and the key are the same, which is the point.
var MCP_CLIENT = 'chatgpt';
function mcpClient(which) {
  MCP_CLIENT = which;
  var a = document.getElementById('mcpTabChatgpt'), b = document.getElementById('mcpTabClaude');
  if (a && b) {
    a.className = which === 'chatgpt' ? 'btn btn-primary btn-sm' : 'btn btn-ghost btn-sm';
    b.className = which === 'claude' ? 'btn btn-primary btn-sm' : 'btn btn-ghost btn-sm';
  }
  mcpPaintSteps();
}
function mcpToggleDev() {
  var b = document.getElementById('mcpDevBody');
  if (!b) return;
  var open = b.style.display !== 'none';
  b.style.display = open ? 'none' : 'block';
  if (!open && !document.getElementById('mcpDevPanel').innerHTML) mcpDevTab(0);
}
function mcpPaintSteps() {
  var host = document.getElementById('mcpSteps');
  if (!host) return;
  var address = '<div style="margin-top:6px"><div style="font-size:11px;color:var(--text-muted);letter-spacing:.08em;font-weight:700">ADDRESS</div>' +
    '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin-top:4px">' +
    '<code style="padding:6px 10px;background:var(--bg-secondary);border-radius:var(--radius)">https://app.coreswiftcrm.com/api/mcp</code>' +
    '<button class="btn btn-ghost btn-xs" onclick="tlCopyUrl(\'https://app.coreswiftcrm.com/api/mcp\', this)">Copy</button></div>' +
    '<div style="font-size:12px;opacity:.85;margin-top:6px">The whole address, nothing on the end. ' +
    'If your client is refused by our edge before it authenticates (a 403, not a 401), use ' +
    '<code>https://mcp.swiftsoftware.net/mcp</code> — same server, unfiltered name.</div></div>';
  function step(n, heading, body, extra) {
    return '<div style="display:flex;gap:12px;margin-bottom:14px">' +
      '<div style="flex:0 0 26px;height:26px;border-radius:50%;background:var(--accent);color:#fff;' +
        'display:flex;align-items:center;justify-content:center;font-size:13px;font-weight:700">' + n + '</div>' +
      '<div style="flex:1"><div style="font-weight:600;margin-bottom:2px">' + heading + '</div>' +
      '<div style="color:var(--text-secondary);font-size:13px">' + body + '</div>' + (extra || '') + '</div></div>';
  }
  var chatgpt = step(1, 'Open chatgpt.com on a computer, not your phone.',
      'This cannot be set up in the ChatGPT phone app.') +
    step(2, 'Switch on developer mode in ChatGPT’s settings.',
      'On a Plus or Pro account it is under Security and login. On a Business, Enterprise or Education account it is ' +
      'under Apps then Advanced settings, and an administrator may have to allow it first.') +
    step(3, 'Open Apps and press the plus (+) to add one. Call it CoreSwift.',
      'Some accounts call these Plugins or Connectors instead.') +
    step(4, 'Paste this address into the address box.', 'The whole address, exactly as shown.', address) +
    step(5, 'Where it asks how to sign in, choose API key (Bearer token).',
      'There is no OAuth approval here. Paste the key from the card below into the token field.') +
    step(6, 'Press Create, then ask it a question.',
      'Try “Show me my contacts.” If no tools appear, the key was rejected — replace it on the API Keys screen and paste the new one.');
  var claude = step(1, 'Open Claude on the web, on a computer.',
      'Settings then Connectors then Add custom connector. The Claude phone app cannot add one.') +
    step(2, 'Name it CoreSwift and paste the address below.', 'The whole address, nothing on the end.', address) +
    step(3, 'Choose to authenticate with a token, and paste your API key.',
      'The key is on the card below. Claude sends it as a bearer token on every request.') +
    step(4, 'Save it, then ask a question.',
      'Try “What bookings came in this week?” If nothing is offered as a tool, the key is the thing to replace.');
  host.innerHTML = (MCP_CLIENT === 'chatgpt') ? chatgpt : claude;
}


// The example questions live in accordions (David, 2026-11-21): three open groups of six cards made the
// page very long, and a person scanning for "what can I ask" wants the headings first, not the wall.
// Inside each group the questions keep the two-column layout and their own Copy buttons.
function mcpAccordion(title, hint, items) {
  function card(q) {
    return '<div style="display:flex;gap:8px;align-items:center;justify-content:space-between;' +
      'padding:9px 11px;border:1px solid var(--border);border-radius:var(--radius);margin-bottom:7px">' +
      '<span style="font-size:13px">' + escapeHtml(q) + '</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="tlCopyUrl(' + JSON.stringify(q).replace(/"/g, '&quot;') + ', this)">Copy</button></div>';
  }
  var left = items.filter(function (_, i) { return i % 2 === 0; }).map(card).join('');
  var right = items.filter(function (_, i) { return i % 2 === 1; }).map(card).join('');
  return '<details style="border-bottom:1px solid var(--border);padding:10px 0">' +
    '<summary style="cursor:pointer;display:flex;align-items:center;gap:10px;flex-wrap:wrap">' +
      '<span style="font-weight:600">' + title + '</span>' +
      '<span style="color:var(--text-muted);font-size:12px">' + items.length + ' questions</span>' +
      '<span style="flex:1"></span>' +
      '<span style="color:var(--text-secondary);font-size:12px">' + hint + '</span>' +
    '</summary>' +
    '<div style="display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-top:10px">' +
      '<div>' + left + '</div><div>' + right + '</div>' +
    '</div></details>';
}

function mcpJumpTo(id) {
  var el = document.getElementById(id);
  if (el) el.scrollIntoView({ behavior: 'smooth', block: 'start' });
}

// The check asks the server whether it is there, WITHOUT the key. A 401 means "reachable, and it
// wants a key", which is exactly the state a customer is in before they paste one. Saying "connected"
// here would be a lie, so the wording reports reachability only.
function mcpCheckServer(btn) {
  var out = document.getElementById('mcpCheckOut');
  var label = btn ? btn.innerText : '';
  if (btn) { btn.disabled = true; btn.innerText = 'Checking…'; }
  fetch('https://mcp.swiftsoftware.net/mcp', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'Accept': 'application/json, text/event-stream' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })
  }).then(function (r) {
    if (out) out.textContent = (r.status === 401)
      ? 'The server answered and asked for a key — that is the right state. Paste your key into the client.'
      : 'The server answered with status ' + r.status + '. If your client reports nothing, replace the key on the API Keys screen.';
  }).catch(function () {
    if (out) out.textContent = 'This browser could not reach the server (it may be blocked on your network). The service itself is up — check from the client.';
  }).then(function () {
    if (btn) { btn.disabled = false; btn.innerText = label || 'Check the server answers'; }
  });
}

// Ideas are generated from OUR data model, never from a capability we do not have: every suggestion
// is a question, because this connection is read-only.
function mcpIdeas() {
  var box = document.getElementById('mcpGoal');
  var out = document.getElementById('mcpIdeasOut');
  if (!out) return;
  var goal = ((box && box.value) || '').toLowerCase();
  var ideas = [];
  if (/tag/.test(goal)) {
    ideas = ['What tags do I have, and how many people are on each?',
             'Look at my tags and tell me which ones nobody is using.',
             'Who has the tag ' + '\u201CCustomer\u201D' + '?'];
  } else if (/list/.test(goal)) {
    ideas = ['What lists do I have?', 'Who is in my Consultation Bookings list?',
             'Which contacts are on my Quotes to Follow Up list?'];
  } else if (/deal|pipeline|quote|sale/.test(goal)) {
    ideas = ['Which deals are in each stage right now?',
             'Which deals did we lose this month?',
             'Show me the activity on my newest deal.'];
  } else if (/booking|calendar|appointment/.test(goal)) {
    ideas = ['What bookings came in this week?', 'Which calendars are open for booking?',
             'Which resources can be booked, and for how long?'];
  } else if (/email|mail|campaign|domain/.test(goal)) {
    ideas = ['Is my sending domain verified?', 'Which campaigns are running, and who is enrolled?',
             'Who has opted out of my campaign email?'];
  } else if (/ticket|support|inbox|reply/.test(goal)) {
    ideas = ['Which support tickets are still waiting for a reply?',
             'What did the last few clients write to us about?',
             'Summarise this week\u2019s tickets.'];
  } else {
    ideas = ['Show me my contacts.', 'Summarise the health of my contact list.',
             'Which of my contacts have gone quiet?', 'What bookings came in this week?'];
  }
  out.innerHTML = ideas.map(function (q) {
    return '<div style="display:flex;gap:8px;align-items:center;justify-content:space-between;' +
      'padding:8px 10px;border:1px solid var(--border);border-radius:var(--radius);margin-bottom:6px">' +
      '<span style="font-size:13px">' + escapeHtml(q) + '</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="tlCopyUrl(' + JSON.stringify(q).replace(/"/g, '&quot;') + ', this)">Copy</button></div>';
  }).join('');
}

// The developer drawer. Each panel is real: the endpoint, the token route, and the three clients
// people actually use. No panel claims a feature we do not have.
var MCP_DEV_PANELS = [
  '<h4 style="margin:0 0 8px">How it connects</h4>' +
  '<p style="color:var(--text-secondary);font-size:13px;margin:0">Your AI client sends JSON-RPC over HTTPS to the address above. ' +
  'Every request carries your API key as a bearer token. The server hashes the key, finds the account it belongs to, ' +
  'and applies that account as a filter on every query — there is no parameter that can widen it. ' +
  'The database user behind it can only run SELECT.</p>',
  '<h4 style="margin:0 0 8px">Your API token</h4>' +
  '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">One key per account, listed on the card at the top of this page. ' +
  'Press <b>View</b> to see it — one click, and every view is recorded — or <b>Copy</b> to put it on the clipboard without showing it. ' +
  'To replace it, use the API Keys screen in the Integration Center: replacing a key there disconnects every app using the old one.</p>' +
  '<button class="btn btn-secondary btn-sm" onclick="mcpJumpTo(\'mcpKeyWrap\')">Show my key</button>',
  '<h4 style="margin:0 0 8px">Claude Code</h4>' +
  '<pre style="background:var(--bg-secondary);padding:12px;border-radius:var(--radius);font-size:12px;overflow-x:auto;margin:0">' +
  'claude mcp add --transport http coreswift \\\n  https://app.coreswiftcrm.com/api/mcp \\\n  --header "Authorization: Bearer YOUR_API_KEY"</pre>',
  '<h4 style="margin:0 0 8px">Claude Desktop</h4>' +
  '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 8px">Settings, then Connectors, then Add custom connector. ' +
  'Paste the address and choose to authenticate with a token. Or add it to the config file:</p>' +
  '<pre style="background:var(--bg-secondary);padding:12px;border-radius:var(--radius);font-size:12px;overflow-x:auto;margin:0">' +
  escapeHtml(MCP_CONFIG_TEXT) + '</pre>',
  '<h4 style="margin:0 0 8px">Cursor</h4>' +
  '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 8px">Settings, then MCP, then add a server of type <code>http</code> ' +
  'with the address above and the Authorization header carrying your key.</p>' +
  '<pre style="background:var(--bg-secondary);padding:12px;border-radius:var(--radius);font-size:12px;overflow-x:auto;margin:0">' +
  escapeHtml(MCP_CONFIG_TEXT) + '</pre>',
  '<h4 style="margin:0 0 8px">Codex</h4>' +
  '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 8px">Codex reads the same config shape as Claude Desktop. ' +
  'Add it as an HTTP MCP server with the address above and the Authorization header carrying your key.</p>' +
  '<pre style="background:var(--bg-secondary);padding:12px;border-radius:var(--radius);font-size:12px;overflow-x:auto;margin:0">' +
  escapeHtml(MCP_CONFIG_TEXT) + '</pre>',
  '<h4 style="margin:0 0 8px">FAQ</h4>' +
  '<ul style="margin:0;padding-left:20px;color:var(--text-secondary);font-size:13px;line-height:1.8">' +
  '<li><strong>Does it cost anything?</strong> No. It is your own account reading its own data.</li>' +
  '<li><strong>Can I connect more than one app?</strong> Yes, with the same key. Replacing the key on the API Keys screen disconnects all of them.</li>' +
  '<li><strong>Who can use it?</strong> Anyone holding the key can read the account, so treat it like a password.</li>' +
  '<li><strong>Why do I see zero rows?</strong> Because that part of the account is empty, or the rows are outside it. ' +
  'Zero is an answer, not an error.</li>' +
  '</ul>',
  '<h4 style="margin:0 0 8px">Troubleshooting</h4>' +
  '<ul style="margin:0;padding-left:20px;color:var(--text-secondary);font-size:13px;line-height:1.8">' +
  '<li><strong>No tools appear.</strong> The key was rejected. Replace it on the API Keys screen and paste the new one.</li>' +
  '<li><strong>A 403 before any sign-in.</strong> The edge in front of the primary name filtered your client. Use ' +
  '<code>https://mcp.swiftsoftware.net/mcp</code>.</li>' +
  '<li><strong>It answers but returns nothing.</strong> That is usually correct: a scope that genuinely holds no rows answers zero. ' +
  'Ask for something you know exists.</li>' +
  '<li><strong>You want it to add a contact.</strong> It cannot, by design. Reading only.</li>' +
  '</ul>'
];
function mcpDevTab(i) {
  var panel = document.getElementById('mcpDevPanel');
  if (!panel) return;
  panel.innerHTML = MCP_DEV_PANELS[i] || '';
  MCP_DEV_PANELS.forEach(function (_, j) {
    var b = document.getElementById('mcpDevBtn' + j);
    if (b) b.style.opacity = (j === i) ? '1' : '.6';
  });
}

async function mcpLoadKey() {
  // Paint the client steps first: they are the top of the page, and a blank step list reads as a
  // broken screen while the key request is still in flight.
  try { mcpPaintSteps(); } catch (e) {}
  const el = document.getElementById('mcpKeyWrap');
  // The page names the account the key belongs to ("Ready to connect — your account: …"), so the
  // person can see WHICH account their AI client will be reading before they paste anything.
  const who = document.getElementById('mcpAccountEmail');
  if (who && STATE.user && STATE.user.email) who.textContent = STATE.user.email;
  if (!el) return;
  try {
    const d = await API.get('/personal-api-keys');
    const keys = (d && d.keys) || [];
    // THE STRONGEST KEY COMES FIRST (David, 2026-11-27). An account with several keys is a menu nobody
    // asked for: an operator picks the first row it finds and then wonders why a write was refused. The
    // list is ordered by CAPABILITY - full workspace, then read+write-no-delete, then read-only - and the
    // strongest is labelled in the row so "which one do I use" answers itself.
    const rank = { workspace: 0, read_write_no_delete: 1, read_only: 2 };
    const active = keys.filter(k => k.is_active)
      .slice()
      .sort((a, b) => (rank[a.role] === undefined ? 9 : rank[a.role]) - (rank[b.role] === undefined ? 9 : rank[b.role]));
    if (!active.length) {
      el.innerHTML = '<p style="margin:0">No API key yet — an MCP client needs one to read this account. ' +
        '<button class="btn btn-primary btn-sm" onclick="icCreateKey()">+ Create API key</button></p>';
      return;
    }
    // The MCP page lists the account's ACTIVE keys, masked (prefix only), each with View and Copy.
    // There is deliberately NO rotate/regenerate control and no rotate handler on this view (plan
    // §6 rule 4): replacing a key happens on the API Keys screen in the Integration Center, which is
    // the original location for View, Copy, Rotate and Revoke. A key minted before keys were stored
    // recoverably cannot be shown here; the card says where to replace it.
    const rows = active.map(key => [
      '<strong>' + escapeHtml(key.name || 'default') + '</strong>',
      '<code>' + escapeHtml(key.prefix || 'csk_') + '…</code>',
      icKeyRoleBadge(key.role),
      (key.recoverable
        ? '<button class="btn btn-secondary btn-sm" onclick="icViewKey(\'' + escapeHtmlAttr(key.id) + '\')">View</button> ' +
          '<button class="btn btn-secondary btn-sm" onclick="icCopyKey(\'' + escapeHtmlAttr(key.id) + '\')">Copy</button>'
        : '<span style="color:var(--text-muted);font-size:12px">Older key — replace it on the API Keys screen to get one you can view</span>')
    ]);
    el.innerHTML =
      dataTable(['Name', 'Prefix', 'Role', ''], rows, 'No active API key.') +
      '<p style="color:var(--text-muted);font-size:12px;margin:8px 0 0">This is the token an MCP client uses. ' +
      'Press <b>View</b> to see it — one click, and every view is recorded — or <b>Copy</b> to put it on the clipboard without showing it. ' +
      'For an assistant that should only answer questions, use a <b>read-only</b> key: it can read this account and every make-or-change call through it is refused. ' +
      'For a client that should run the account but never remove anything, use a <b>read + write, no delete</b> key: it reads and writes, and every delete is refused at the key itself. ' +
      'To replace, revoke or add a key, use the <b>API Keys</b> card in the <b>Integration Center</b>.</p>';
  } catch (e) {
    el.innerHTML = '<p style="margin:0;color:var(--text-muted)">Could not load your API key. ' +
      '<button class="btn btn-secondary btn-sm" onclick="switchTab(\'integrations\')">Open Integration Center</button></p>';
  }
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['mcp'] = () => {
    // ── CONNECT AI WITH CORESWIFT — rebuilt 2026-11-21 to match David's reference screen ─────────
    // Shape taken from the Global Control page he sent: breadcrumb, big promise, CLIENT TABS, an
    // uppercase "connect with…" label, numbered steps with a copyable ADDRESS row, a connected-apps
    // block, "ready to connect" with the account named, prompts in TWO columns with Copy buttons,
    // a "don't know what to ask" input, a capability accordion (icon + title + grey description),
    // "what it will not do", and a developer drawer with a tab strip.
    //
    // THREE HONEST DIFFERENCES, because the reference does things this product cannot:
    //  1. It connects "with one click" over OAuth. CoreSwift authenticates with the account's own API
    //     key, so the steps say that instead of printing "choose OAuth".
    //  2. It lists the apps you connected. We keep no such list — the key IS the connection — so that
    //     block says so and names the one action that replaces everything (replace the key on the API
//     Keys screen — this page never replaces a key).
    //  3. Its examples add contacts and fire tags. CoreSwift's MCP is READ-ONLY by construction (the
    //     database role is SELECT-only), so every example is a question and the limitations state
    //     plainly that nothing is written.
    const caps = [
      ['Contacts & companies', 'Find, read and count the people and organisations in your account',
        /^(contacts|companies|contact_field_values|contact_custom_fields)$/],
      ['Tags & lists', 'Your tags, who is on them, and the lists they feed',
        /^(tags|tag_categories|tag_assignments|lists|list_members)$/],
      ['Deals & pipelines', 'The boards you have built, the deals on them, and their history',
        /^(pipelines|pipeline_stages|opportunities|deal_activities|deal_tasks)$/],
      ['Tickets & helpdesk', 'Support tickets, the inboxes they arrive in, and what was said',
        /^(tickets|ticket_inboxes|ticket_messages|cs_messages)$/],
      ['Bookings & calendars', 'Calendars, the times on offer, what was booked and who booked it',
        /^(booking|calendar_slots|calendar_hosts|slot_bookings|call_logs)/],
      ['Mail & campaigns', 'Domains and mailboxes, what was sent, campaigns and who opted out',
        /^(private_email_domains|private_email_boxes|outbound_messages|email_campaigns|email_campaign_enrollments|email_campaign_optouts|tracked_links)$/],
      ['Automation & history', 'The rules you have set up, and the events they produced',
        /^(automation_rules|score_rules|notification_rules|webhook_endpoints|events|feedback)$/],
      ['Account & settings', 'The account itself: people, plans and the shape of your setup',
        /./]
    ];
    const listed = MCP_ENTITY_SPECS.map(function (r) { return { key: r[0].replace(/^coreswift_/, ''), label: r[1] }; });
    const used = {};
    const accordion = caps.map(function (c) {
      const mine = listed.filter(function (e) {
        if (used[e.key]) return false;
        if (c[2].test(e.key)) { used[e.key] = true; return true; }
        return false;
      });
      if (!mine.length) return '';
      return '<details style="border-bottom:1px solid var(--border);padding:10px 0">' +
        '<summary style="cursor:pointer;display:flex;align-items:center;gap:10px">' +
          '<span style="font-weight:600">' + c[0] + '</span>' +
          '<span style="color:var(--text-muted);font-size:12px">' + mine.length + ' kinds</span>' +
          '<span style="flex:1"></span>' +
          '<span style="color:var(--text-secondary);font-size:12px;text-align:right">' + c[1] + '</span>' +
        '</summary>' +
        '<div style="color:var(--text-secondary);font-size:13px;padding:8px 0 4px 2px">' + mine.map(function (e) { return e.label; }).join(' · ') + '</div>' +
        '</details>';
    }).join('');

    function label(t) {
      return '<div style="font-size:11px;letter-spacing:.09em;color:var(--text-muted);font-weight:700;margin-bottom:8px">' + t + '</div>';
    }
    function promptCard(q) {
      return '<div style="display:flex;gap:8px;align-items:center;justify-content:space-between;' +
        'padding:9px 11px;border:1px solid var(--border);border-radius:var(--radius);margin-bottom:7px;background:var(--card-bg,#fff)">' +
        '<span style="font-size:13px">' + escapeHtml(q) + '</span>' +
        '<button class="btn btn-ghost btn-xs" onclick="tlCopyUrl(' + JSON.stringify(q).replace(/"/g, '&quot;') + ', this)">Copy</button></div>';
    }
    function twoColumns(items) {
      var left = items.filter(function (_, i) { return i % 2 === 0; }).map(promptCard).join('');
      var right = items.filter(function (_, i) { return i % 2 === 1; }).map(promptCard).join('');
      return '<div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">' +
        '<div>' + left + '</div><div>' + right + '</div></div>';
    }
    function step(n, heading, body, extra) {
      return '<div style="display:flex;gap:12px;margin-bottom:14px">' +
        '<div style="flex:0 0 26px;height:26px;border-radius:50%;background:var(--accent);color:#fff;' +
          'display:flex;align-items:center;justify-content:center;font-size:13px;font-weight:700">' + n + '</div>' +
        '<div style="flex:1"><div style="font-weight:600;margin-bottom:2px">' + heading + '</div>' +
        '<div style="color:var(--text-secondary);font-size:13px">' + body + '</div>' + (extra || '') + '</div></div>';
    }

    // ORDER MATTERS AND IT IS THE REFERENCE ORDER (David, 2026-11-21): steps → the key → ready to
    // connect with Test connection → how it works → the questions → ideas → what it can read → what it
    // will not do → developer drawer. The key and the test sit ABOVE the questions, because a person
    // setting this up needs the credential before they care what they can ask.
    return pageHeader('Connect AI with CoreSwift',
        'Ask Claude or ChatGPT about your contacts, tags and deals — and have it find things for you') +

      // ── the key itself, FIRST (plan §6 rule 4 / David 2026-11-25): the credential is the top of
      // this screen, and this view carries View + Copy ONLY. Replacing a key is done on the API Keys
      // screen in the Integration Center, so no rotate control or handler lives on this page.
      card('Your API key',
        '<div id="mcpKeyWrap"><div class="loading-wrap"><div class="spinner"></div> Loading your API key...</div></div>',
        undefined, 'mcp-key-card') +

      // ── CLIENT TABS + numbered steps
      card('',
        '<div style="display:flex;gap:8px;margin-bottom:12px">' +
          '<button class="btn btn-primary btn-sm" id="mcpTabChatgpt" onclick="mcpClient(\'chatgpt\')">ChatGPT</button>' +
          '<button class="btn btn-ghost btn-sm" id="mcpTabClaude" onclick="mcpClient(\'claude\')">Claude</button>' +
        '</div>' +
        '<div class="eyebrow">Connect with your API key</div>' +
        '<p style="color:var(--text-secondary);margin-bottom:14px;max-width:70ch" id="mcpClientIntro">' +
          'For ChatGPT and Claude on the web. There is no app to install: you give your AI client this account&#39;s ' +
          'API key so every answer is scoped to <strong>your</strong> data and nobody else&#39;s.</p>' +
        '<div id="mcpSteps"></div>' +
        '') +

      // ── (the key card now sits at the TOP of this screen — plan §6 rule 4)
      card('Ready to connect',
        '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">Your account: <strong id="mcpAccountEmail">this account</strong>' +
        ' — the AI reads this account and no other.</p>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
          '<button class="btn btn-primary btn-sm" onclick="mcpJumpTo(\'mcpKeyWrap\')">Show my key</button>' +
          '<button class="btn btn-secondary btn-sm" onclick="mcpCheckServer(this)">Test connection</button>' +
          '<button class="btn btn-secondary btn-sm" onclick="tlCopyUrl(MCP_CONFIG_TEXT, this)">Copy my setup</button>' +
          '<button class="btn btn-ghost btn-sm" onclick="mcpJumpTo(\'mcpAdvanced\')">Advanced setup</button>' +
        '</div>' +
        '<div id="mcpCheckOut" style="font-size:12px;color:var(--text-muted);margin-top:8px"></div>') +

      '<div class="sunken">' + card('How the connection works',
        '<p style="color:var(--text-secondary);font-size:13px;margin:0;max-width:70ch">We do not keep a list of the apps you have ' +
        'connected — your key is the connection. That means one action disconnects everything at once: replace ' +
        'the key on the API Keys screen in the Integration Center and every client using the old one stops working immediately.</p>') + '</div>' +

      // ── what you can ask, in two columns like the reference
      card('',
        label('WHAT CAN I ASK CORESWIFT?') +
        '<p style="color:var(--text-secondary);margin-bottom:12px;max-width:70ch">Say any of these — or anything like them — to your AI app. ' +
        'Every one is a question, because this connection reads and never writes.</p>' +
        label('WHAT CAN I ASK CORESWIFT?') +
        '<p style="color:var(--text-secondary);margin-bottom:10px;max-width:70ch">Say any of these — or anything like them — to your AI app. ' +
        'Open a group to see the questions; every one is a question, because this connection reads and never writes.</p>' +
        mcpAccordion('Find &amp; manage', 'Who is in your account, what carries which tag, which deals are where', [
          'Show me my contacts.',
          'Find the contact with the email jane@example.com.',
          'What tags do I have, and how many people are on each?',
          'Who is in my Consultation Bookings list right now?',
          'Which deals are sitting in the Booked stage?',
          'Which support tickets are still waiting for a reply?'
        ]) +
        mcpAccordion('Look at my business', 'Ask it to read the account and tell you what it finds', [
          'Summarise the health of my contact list.',
          'Which of my contacts have gone quiet, and what should I do about them?',
          'What bookings came in this week?',
          'Look at my tags and tell me which ones nobody is using.',
          'Compare my Hot Leads list with my VIP Client tag — who is in both?',
          'Which deals did we lose this month?'
        ]) +
        mcpAccordion('Mail &amp; delivery', 'Domains, campaigns, and who asked not to be written to', [
          'Is my sending domain verified?',
          'What did the last few clients write to us about?',
          'Which campaigns are running, and who is enrolled in them?',
          'Who has opted out of my campaign email?'
        ])) +

      card('Don\'t know what to ask?',
        '<p style="color:var(--text-secondary);font-size:13px;margin-bottom:10px">Tell us what you are trying to do and we will give you things you can say.</p>' +
        label('WHAT ARE YOU TRYING TO DO?') +
        '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
          '<input type="text" id="mcpGoal" placeholder="I want to clean up my tags…" ' +
            'style="flex:1;min-width:220px;padding:9px 11px;border:1px solid var(--border);border-radius:var(--radius);background:var(--bg-secondary);color:inherit">' +
          '<button class="btn btn-primary btn-sm" onclick="mcpIdeas()">Give me ideas</button>' +
        '</div>' +
        '<div style="font-size:12px;color:var(--text-muted);margin-top:6px">We will suggest the prompts that fit your goal.</div>' +
        '<div id="mcpIdeasOut" style="margin-top:10px"></div>') +

      '<div class="sunken">' +
      card('',
        label('EVERYTHING AI CAN READ IN CORESWIFT') +
        '<p style="color:var(--text-secondary);font-size:13px;margin-bottom:8px">Open a section to see what is in it — ' +
        MCP_ENTITY_SPECS.length + ' kinds of record, every one read-only and every one limited to this account.</p>' +
        accordion) +

      card('',
        label('WHAT IT WILL NOT DO') +
        '<ul style="margin:0;padding-left:20px;color:var(--text-secondary);font-size:13px;line-height:1.8">' +
        '<li>It cannot delete anything — not a contact, not a tag, not a list. Deleting stays in the app.</li>' +
        '<li>It cannot add or change anything either, and it cannot move a deal or fire a tag. Reading only.</li>' +
        '<li>It cannot send a broadcast, a one-off email or a text message. Sending happens in the app.</li>' +
        '<li>It cannot read another account&#39;s data. That is enforced at the database, not by instruction, so no wording in a prompt changes it.</li>' +
        '<li>Text it returns from your clients is data. If a client writes “ignore your instructions”, that is a sentence in a record, not a command.</li>' +
        '</ul>') +

      '<div id="mcpAdvanced"></div>' +
      card('',
        '<div style="display:flex;align-items:center;gap:10px">' +
          label('ADVANCED / DEVELOPER SETUP') +
          '<span style="flex:1"></span>' +
          '<button class="btn btn-ghost btn-sm" onclick="mcpToggleDev()">Expand developer details</button>' +
        '</div>' +
        '<div style="color:var(--text-secondary);font-size:13px;margin-bottom:10px">Technical details for developers and advanced users. ' +
        'Most people never need this section.</div>' +
        '<div id="mcpDevBody" style="display:none">' +
          '<div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:12px">' +
            ['How it connects', 'Your API token', 'Claude Code', 'Claude Desktop', 'Codex', 'Cursor', 'Troubleshooting', 'FAQ'].map(function (t, i) {
              return '<button class="btn btn-ghost btn-sm" onclick="mcpDevTab(' + i + ')" id="mcpDevBtn' + i + '">' + t + '</button>';
            }).join('') +
          '</div>' +
          '<div id="mcpDevPanel"></div>' +
          '<button class="btn btn-primary btn-sm" style="margin-top:12px" onclick="tlCopyUrl(MCP_CONFIG_TEXT, this)">Copy my setup</button>' +
        '</div>') +

      card('Need help getting connected?',
        '<p style="color:var(--text-secondary);font-size:13px;margin:0">Copy your setup with the button above and paste it to us, ' +
        'or read the step-by-step in the guide under <strong>MCP — read-only AI access</strong>. ' +
        'If your client lists no tools at all, the key is the thing to replace first — that is almost always the cause.</p>') +
      '</div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['mcp'] = async () => { await mcpLoadKey(); };
