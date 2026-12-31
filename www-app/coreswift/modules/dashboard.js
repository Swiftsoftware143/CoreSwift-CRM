/* CoreSwift console module: dashboard
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

let PL_CURRENCY = null;

function plMoney(value, currency) {
  if (value === null || value === undefined || value === '') return '—';
  const n = Number(value);
  if (!isFinite(n)) return '—';
  // No currency, no dollar sign: an amount whose currency is unknown is not a dollar amount.
  if (!currency) return n.toLocaleString(undefined, { maximumFractionDigits: 2 });
  try {
    return n.toLocaleString(undefined, { style: 'currency', currency: currency, maximumFractionDigits: 2 });
  } catch (_) {
    return currency + ' ' + n.toLocaleString(undefined, { maximumFractionDigits: 2 });
  }
}

// Won value is per currency: an account selling in two currencies has two figures, never one
// number that adds dollars to euros (David, 2026-11-20). `total_revenue` is null in that case.
function dashWonValue(stats) {
  if (!stats) return '—';
  const rows = Array.isArray(stats.revenue_by_currency) ? stats.revenue_by_currency : [];
  if (rows.length > 1) {
    return rows.map(function (r) { return plMoney(r.value, r.currency); }).join(' + ');
  }
  if (rows.length === 1) return plMoney(rows[0].value, rows[0].currency);
  // No currency named anywhere → no currency symbol: `plMoney` with a blank code prints the
  // number alone. (`money()` was never defined; this tile threw before the deal tab's own
  // formatter existed, and the dashboard showed a red "money is not defined" instead of a figure.)
  return stats.total_revenue === null || stats.total_revenue === undefined
    ? '—'
    : plMoney(stats.total_revenue, PL_CURRENCY || '');
}

// Open pipeline: the money still in play, and how many deals carry it. Every tile on this screen
// names its own source, and this one's is GET /api/deals/report — whose per-pipeline `reporting`
// block is ALREADY converted to the account's reporting currency (`unconverted_count` names any
// deal that had no rate, so the figure can say so instead of quietly leaving it out). Same rule as
// won value: one number per currency, never dollars added to euros (David, 2026-11-20).
// Returns null when the route did not answer, so the tile paints '—' rather than a fabricated 0.
function dashOpenTotals(report) {
  if (!report || !Array.isArray(report.reports)) return null;
  const byCur = {};
  let deals = 0, unconverted = 0, seen = false;
  report.reports.forEach(function (r) {
    if (!r) return;
    const rep = r.reporting || {};
    const cur = rep.currency || r.currency || '';
    const v = Number(rep.open_value);
    if (isFinite(v)) { byCur[cur] = (byCur[cur] || 0) + v; seen = true; }
    const c = Number(rep.open_count);
    if (isFinite(c)) { deals += c; seen = true; }
    const u = Number(rep.unconverted_count);
    if (isFinite(u)) unconverted += u;
  });
  if (!seen) return null;
  const keys = Object.keys(byCur);
  const text = keys.length > 1
    ? keys.map(function (c) { return plMoney(byCur[c], c); }).join(' + ')
    : plMoney(keys.length ? byCur[keys[0]] : 0, keys.length ? keys[0] : (PL_CURRENCY || ''));
  return { deals: deals, text: text, unconverted: unconverted };
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['dashboard'] = () => {
    return pageHeader('Dashboard', 'Overview of your CRM performance') +
    '<div id="firstSteps"></div>' +
    '<div id="dashAwaiting"></div>' +
    '<div id="dashMailFail"></div>' +
    '<div id="dashFollowups"></div>' +
    '<div class="stats-grid" id="statsGrid"><div class="loading-wrap"><div class="spinner"></div> Loading stats...</div></div>' +
    '<div id="dashboardExtra"></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['dashboard'] = async () => {
    const statsGridEl = document.getElementById('statsGrid');
    if (!statsGridEl) return;
    // EVERY tile names its SOURCE OF TRUTH and only ever renders a number that came back from it.
    // This loader used to render eight tiles, six of them from keys GET /api/dashboard/stats has
    // never answered (`stats.active_deals || stats.deals || 0`), so every tenant was shown a hard 0
    // it could not tell from a real one — and the route's real won value had no surface at all
    // (kanban t_02c55c8c).
    //   total_contacts / total_companies / total_opportunities / total_revenue -> GET /api/dashboard/stats
    //   Pipelines     -> GET /api/pipelines       (the tenant's ACTIVE pipelines — the read its tab makes)
    //   Open Tickets  -> GET /api/tickets/stats   (count of status = 'open')
    //   Tracked Links -> GET /api/tracked-links   (the tenant's links)
    //   Open Deals / Open Pipeline -> GET /api/deals/report (per-pipeline reporting currency)
    // A source that does not answer (module off -> 402, endpoint down) renders '—', never a fabricated
    // 0. Two tiles were DROPPED because there is no source to name: "Emails Sent" (nothing in this API
    // exposes a sent-email count) and "Events This Week" (GET /api/events filters by source /
    // event_type only — there is no week window, so "this week" could only be guessed). The admin
    // console carries the SAME tiles from the SAME keys: change the two shells together.
    // A source BLOCKED BY THE PLAN is not a failure: 402 carries the server's own sentence
    // ("Support tickets is not available on your current plan. Upgrade to access it."). Rendering a
    // mute '—' for it made every Free account's Open Tickets tile look broken, with no way to tell
    // a plan gate from an outage (measured in Chromium 2026-10-23, app.coreswiftcrm.com). A gated
    // source now renders the tile with the plan note under its label and the server's sentence as
    // its tooltip; a genuine failure still renders the bare '—'.
    const source = async (p) => {
      try { return { value: await API.get(p) }; }
      catch (e) { return { value: null, gated: !!(e && e.planGate), note: (e && e.planMessage) || '' }; }
    };
    const cnt = (v) => (typeof v === 'number' && isFinite(v)) ? v : '—';
    const money = (v) => (typeof v === 'number' && isFinite(v)) ? '$' + v.toFixed(2) : '—';
    try {
      const [statsS, pipesS, ticketsS, linksS, dealsS] = await Promise.all([
        source('/dashboard/stats'), source('/pipelines'), source('/tickets/stats'),
        source('/tracked-links'), source('/deals/report')
      ]);
      const stats = statsS.value, pipes = pipesS.value, tickets = ticketsS.value, links = linksS.value;
      const openTotals = dashOpenTotals(dealsS.value);
      // The tile that IS gated names the LEVEL that carries it, and nothing else: the plan row
      // settles it (support_tickets is false on Free and present on every paid plan), so the note
      // does not depend on checkPlan() having landed yet — first paint said "this plan" otherwise.
      const gateNote = ticketsS.gated ? 'On paid plans' : '';
      let html = '';
      if (stats || pipes || tickets || links || ticketsS.gated) {
        const items = [
          { icon:'👥', label:'Total Contacts', value: cnt(stats && stats.total_contacts) },
          { icon:'🏢', label:'Companies', value: cnt(stats && stats.total_companies) },
          { icon:'🎯', label:'Opportunities', value: cnt(stats && stats.total_opportunities) },
          { icon:'💰', label:'Won Deal Value', value: dashWonValue(stats) },
          { icon:'🤝', label:'Open Deals', value: openTotals ? cnt(openTotals.deals) : '—', note: dealsS.gated ? 'On paid plans' : '', tip: dealsS.note },
          { icon:'📊', label:'Open Pipeline', value: openTotals ? openTotals.text : '—',
            note: openTotals && openTotals.unconverted > 0
              ? (openTotals.unconverted + (openTotals.unconverted === 1 ? ' deal without a rate' : ' deals without a rate'))
              : (dealsS.gated ? 'On paid plans' : ''), tip: dealsS.note },
          { icon:'📈', label:'Pipelines', value: cnt(pipes && Array.isArray(pipes.pipelines) ? pipes.pipelines.length : null) },
          { icon:'🎫', label:'Open Tickets', value: cnt(tickets && tickets.open), note: gateNote, tip: ticketsS.note },
          { icon:'🔗', label:'Tracked Links', value: cnt(links && Array.isArray(links.links) ? links.links.length : null) },
        ];
        items.forEach(it => {
          html += `<div class="stat-card${it.icon==='👥'?' accent':''}"${it.tip ? ` title="${escapeHtml(it.tip)}"` : ''}>
            <div class="stat-icon">${it.icon}</div>
            <div class="stat-value">${it.value}</div>
            <div class="stat-label">${it.label}</div>
            ${it.note ? `<div class="stat-note" style="font-size:11px;color:var(--text-secondary);margin-top:2px">${escapeHtml(it.note)}</div>` : ''}
          </div>`;
        });
      }
      statsGridEl.innerHTML = html || '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Dashboard stats unavailable — no source answered.</p></div></div>';
      // The card is painted from the SAME answer the Open Tickets tile reads (`GET /api/tickets/stats`),
      // so the tile and the card can never disagree — and a plan that does not include the desk
      // answers 402, which paints nothing (the tile already names the plan).
      paintDashAwaiting(tickets);

    // ── GET SET UP: what is actually true in this account ──────────────────────────────────────
    // This card used to be a special case: it painted ONLY when seven counters were all zero, and it
    // listed three hard-coded steps. So an account half set up — a domain added but never verified, a
    // calendar with nothing bookable, no automation rule, a revoked API key — saw NOTHING and was
    // told nothing, which is the "empty tables look like a broken product" trap. It now asks the
    // server what is true: GET /api/account/setup answers nine checks from real rows, each with the
    // console screen that closes it, so this is a to-do list with doors rather than advice.
    (async function paintSetupCard(){
      const box = document.getElementById('firstSteps');
      if (!box) return;
      let s = null;
      try { s = await API.get('/account/setup'); } catch (_) { box.innerHTML = ''; return; }
      if (!s || typeof s.done !== 'number' || !Array.isArray(s.steps)) { box.innerHTML = ''; return; }

      const HIDDEN_KEY = 'crm_setup_hidden';
      if (s.all_done) {
        box.innerHTML = '<div class="card" data-setup-card="done" style="margin-bottom:16px"><div class="card-body" style="display:flex;gap:10px;align-items:center">' +
          '<span style="font-size:18px">&#9989;</span>' +
          '<div style="flex:1"><div style="font-weight:600">Everything is set up</div>' +
          '<div style="color:var(--text-secondary);font-size:12px">All ' + s.total + ' checks pass: business profile, sending domain, inbox, booking, tags, automation, pipeline, contacts, API key and team.</div></div></div></div>';
        return;
      }
      if (localStorage.getItem(HIDDEN_KEY) === '1') {
        // Hidden is a COLLAPSE, never a delete: one line, and the way back is on it.
        box.innerHTML = '<div class="card" data-setup-card="bar" style="margin-bottom:16px"><div class="card-body" style="display:flex;gap:10px;align-items:center;font-size:13px">' +
          '<span style="flex:1;color:var(--text-secondary)">' + s.done + ' of ' + s.total + ' setup steps done' +
          (s.next ? ' &mdash; next: <strong>' + escapeHtml(s.next.title) + '</strong>' : '') + '</span>' +
          '<button type="button" class="btn btn-ghost btn-xs" data-setup-show="1">Show setup</button></div></div>';
        return;
      }

      let h = '<div class="card" data-setup-card="full" style="margin-bottom:16px"><div class="card-body">';
      h += '<div style="display:flex;align-items:flex-start;gap:12px;margin-bottom:6px">';
      h += '<div style="flex:1"><h3 style="margin:0 0 4px">Get set up</h3>';
      h += '<p style="color:var(--text-secondary);font-size:13px;margin:0">' + s.done + ' of ' + s.total +
           ' done. Each line here is checked against your real data, not against whether anyone clicked it.' +
           (s.next ? ' <strong>Next: ' + escapeHtml(s.next.title) + '.</strong>' : '') + '</p></div>';
      h += '<button type="button" class="btn btn-ghost btn-xs" data-setup-hide="1" title="Hide this list — the count stays on the dashboard">Hide</button>';
      h += '</div>';
      s.steps.forEach(function (st, i) {
        const dot = st.done
          ? '<span style="flex:0 0 22px;height:22px;border-radius:50%;background:#dcfce7;color:#15803d;font-weight:700;font-size:12px;display:flex;align-items:center;justify-content:center">&#10003;</span>'
          : '<span style="flex:0 0 22px;height:22px;border-radius:50%;background:var(--surface-2,#eef2ff);color:var(--text-secondary);font-weight:700;font-size:12px;display:flex;align-items:center;justify-content:center">' + (i + 1) + '</span>';
        h += '<div data-setup-step="' + escapeHtmlAttr(st.key) + '" style="display:flex;gap:12px;align-items:flex-start;padding:10px 0' + (i ? ';border-top:1px solid var(--border,#e2e8f0)' : '') + '">';
        h += dot;
        h += '<div style="flex:1"><div style="font-weight:600;font-size:14px' + (st.done ? ';opacity:.65' : '') + '">' + escapeHtml(st.title) + '</div>';
        h += '<div style="color:var(--text-secondary);font-size:12px;margin:2px 0 4px;max-width:62ch">' + escapeHtml(st.why) + '</div>';
        h += '<div style="font-size:12px;color:var(--text-secondary)"><strong>' + escapeHtml(st.detail || '') + '</strong></div></div>';
        if (!st.done && st.tab) {
          h += '<button type="button" class="btn btn-primary btn-sm" data-setup-go="' + escapeHtmlAttr(st.tab) + '">Open</button>';
        }
        h += '</div>';
      });
      h += '</div>' +
        '<div data-setup-import="1" style="border-top:1px solid var(--border,#e2e8f0);margin-top:6px;padding-top:12px;font-size:13px;color:var(--text-secondary)">' +
        'Bringing contacts from another CRM? <a href="/import" target="_blank" rel="noopener"><strong>Switch to CoreSwift</strong></a> &mdash; ' +
        'match your columns, see what will happen before anything is saved, and undo any time. Nothing starts emailing because of an import.</div>';
      box.innerHTML = h;
    })();
    } catch(e) {
      statsGridEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Dashboard stats unavailable: ${escapeHtml(String(e.message || e))}</p></div></div>`;
    }
    // The plan notices live in #dashboardExtra, which this loader RE-CREATES on every visit to the
    // tab — so the usage readout has to be re-painted here, or a notice (the contacts ceiling, and
    // the help desk's unreadable intake, kanban t_969f576a) renders at boot and then disappears the
    // moment the tenant leaves the Dashboard and comes back. Same GET the boot issues, so the number
    // is also current each time the tab opens.
    loadUsage();
    // The follow-up card is a SECOND read, painted independently: a failure there must never take
    // the stats grid (or the usage notices) down with it.
    paintDashFollowups();
    // …and so is the mail-failure card: a third read, its own paint, its own failure mode.
    paintDashMailFailures();
  };

// ── MAIL THAT DID NOT LEAVE — the first screen says it before a customer has to ask ──────────
// Measured 2026-11-15: a real message was refused by the provider and the only trace was a
// `failed` row nobody was looking at; it sat there for three days. The Monitoring panel now lists
// those rows, but that is a place you have to remember to open. This card reads the SAME read that
// panel makes (`GET /api/comms/messages?channel=email&status=failed`, whose server-computed
// `summary` splits permanent refusals from retryable ones) and paints ONLY when the server
// reported at least one failure — a failed or gated read paints nothing, because "no mail is
// failing" is a claim about the account, not about the request.
// Account admins only, because the door it opens is the admin Monitoring screen.
const DASH_MAIL_ADMIN_ROLES = ['owner', 'account_owner', 'admin', 'agency_admin'];
function paintDashMailFailures() {
  const box = document.getElementById('dashMailFail');
  if (!box) return;
  const role = (STATE.user && STATE.user.role) || '';
  const admin = !!(STATE.user && STATE.user.platform_admin) || DASH_MAIL_ADMIN_ROLES.indexOf(role) >= 0;
  if (!admin) { box.innerHTML = ''; return; }
  API.get('/comms/messages?channel=email&status=failed&per_page=1')
    .then(function (d) {
      const still = document.getElementById('dashMailFail');
      if (still !== box) return;                 // the tab was re-rendered while we waited
      const s = d && d.summary;
      const n = s && typeof s.total === 'number' ? s.total : (d && typeof d.total === 'number' ? d.total : 0);
      if (!n) { box.innerHTML = ''; return; }
      const perm = s && typeof s.permanent === 'number' ? s.permanent : 0;
      const why = perm > 0
        ? perm + (perm === 1 ? ' was refused permanently' : ' were refused permanently') +
          ' — an address or a sending setup to fix, not a button to press'
        : 'each one can be retried from the delivery panel';
      // Counts stay out of 'email(s)': the number is already plural-checked in the sentence.
      box.innerHTML = '<div class="card" data-dash-mail-failed="' + n + '" style="margin-bottom:16px"><div class="card-body">' +
        '<div style="display:flex;align-items:flex-start;gap:12px">' +
        '<div style="flex:1"><h3 style="margin:0 0 4px">Email did not go out</h3>' +
        '<p style="color:var(--text-secondary);font-size:13px;margin:0">' +
        (n === 1 ? '1 email could not be sent' : n + ' emails could not be sent') + ' — ' + escapeHtml(why) + '.</p></div>' +
        '<button type="button" class="btn btn-primary btn-sm" data-ops="dash-mail-open" onclick="switchTab(\'monitoring\')">Open Monitoring</button>' +
        '</div></div></div>';
    })
    .catch(function () { box.innerHTML = ''; });
}

// ── CUSTOMERS WAITING ON A FIRST REPLY — the first screen says who is still waiting ───────────
// Measured 2026-12-06: a customer email ("Can I move my consultation?") sat `new` in its account
// for sixteen days. The bell carries one notice per arrival, but a notice scrolls away and the
// Tickets tab is a place you have to remember to open. This card reads the SAME count the Open
// Tickets tile reads (the `awaiting_reply` block of GET /api/tickets/stats): unanswered, still in
// the queue, oldest first. It paints ONLY when the server reported at least one waiting customer —
// a failed or plan-gated read paints nothing, because "nobody is waiting" is a claim about the
// account and not about the request.
function paintDashAwaiting(tickets) {
  const box = document.getElementById('dashAwaiting');
  if (!box) return;
  const a = tickets && tickets.awaiting_reply;
  const n = a ? (Number(a.count) || 0) : 0;
  if (!a || n < 1) { box.innerHTML = ''; return; }
  const days = Number(a.oldest_days) || 0;
  const wait = days >= 1
    ? 'the oldest has been waiting ' + days + (days === 1 ? ' day' : ' days')
    : 'the oldest arrived today';
  const who = a.oldest_from ? String(a.oldest_from) : '';
  const oldest = a.oldest_subject
    ? (a.oldest_number ? '#' + a.oldest_number + ' · ' : '') + String(a.oldest_subject)
    : '';
  let h = '<div class="card" data-dash-awaiting="' + n + '" style="margin-bottom:16px"><div class="card-body">';
  h += '<div style="display:flex;align-items:flex-start;gap:12px">';
  h += '<div style="flex:1"><h3 style="margin:0 0 4px">Clients waiting for a reply</h3>';
  h += '<p style="color:var(--text-secondary);font-size:13px;margin:0">' +
       (n === 1 ? '1 client wrote in and nobody has answered yet'
                : n + ' clients wrote in and nobody has answered yet') +
       ' — ' + wait + '.</p>';
  if (oldest) {
    h += '<p style="margin:6px 0 0;font-size:13px"><strong>' + escapeHtml(oldest) + '</strong>' +
         (who ? ' — ' + escapeHtml(who) : '') + '</p>';
  }
  h += '</div>';
  h += '<button type="button" class="btn btn-primary btn-sm" data-ops="dash-awaiting-open" onclick="switchTab(\'tickets\')">Open Tickets</button>';
  h += '</div></div></div>';
  box.innerHTML = h;
}

// ── FOLLOW-UPS — the behaviour the product runs by default, on the first screen ──────────────
// A new account lands on a Dashboard whose tiles are all zero, while the default cadence
// (src/automation/defaults.rs) is quietly creating one follow-up task per new lead — visible only
// if the customer thinks to open the Tasks tab. This card reads the SAME list the Tasks tab reads
// (GET /api/tasks?status=open&limit=5 answers open_count / overdue_count plus the rows) and paints
// only from that answer: a failed or plan-gated read paints NOTHING rather than a fabricated zero
// ("No follow-ups" is a claim about the account, not about the request).
async function paintDashFollowups() {
  const box = document.getElementById('dashFollowups');
  if (!box) return;
  let r = null;
  try { r = await API.get('/tasks?status=open&limit=5'); }
  catch (e) { box.innerHTML = ''; return; }
  const still = document.getElementById('dashFollowups');
  if (still !== box) return;                       // the tab was re-rendered while we waited
  if (!r || typeof r.open_count !== 'number') { box.innerHTML = ''; return; }
  const open = Number(r.open_count) || 0;
  const over = Number(r.overdue_count) || 0;
  const rows = Array.isArray(r.tasks) ? r.tasks : [];
  let h = '<div class="card" style="margin-bottom:16px" data-dash-followups="' + (open > 0 ? 'open' : 'none') + '">' +
          '<div class="card-body">';
  h += '<div style="display:flex;align-items:flex-start;gap:12px">' +
       '<div style="flex:1"><h3 style="margin:0 0 4px">Follow-ups</h3>' +
       '<p style="color:var(--text-secondary);font-size:13px;margin:0">' +
       (open > 0
         ? 'Open follow-ups still waiting on a person' +
           (over > 0 ? ' — <strong>' + over + ' past due</strong>.' : '.')
         : 'Nothing is waiting on you. Follow-ups you file — or that CoreSwift&rsquo;s automations raise — land here.') +
       '</p></div>' +
       '<button type="button" class="btn btn-ghost btn-sm" data-ops="dash-followups-all" onclick="switchTab(\'tasks\')">All tasks</button>' +
       '</div>';
  if (open > 0) {
    h += '<div style="display:flex;gap:8px;margin:10px 0 4px;font-size:12px">' +
         '<span class="badge ' + (over > 0 ? 'badge-error' : 'badge-muted') + '">' + over + ' overdue</span>' +
         '<span class="badge badge-muted">' + open + ' open</span></div>';
    const today = new Date().toISOString().slice(0, 10);
    h += '<table class="data-table"><tbody>';
    rows.forEach(function (t) {
      const late = t.status === 'open' && t.due_date && String(t.due_date) < today;
      const who = t.contact_name || t.contact_email || '';
      h += '<tr><td>' + escapeHtml(String(t.title || 'Follow-up')) + '</td>' +
           '<td>' + (who ? escapeHtml(String(who)) : '&mdash;') + '</td>' +
           '<td style="white-space:nowrap">' + (t.due_date ? escapeHtml(String(t.due_date)) : '&mdash;') +
           (late ? ' <span class="badge badge-error">overdue</span>' : '') + '</td></tr>';
    });
    h += '</tbody></table>';
    if (open > rows.length) {
      h += '<p style="color:var(--text-secondary);font-size:12px;margin:8px 0 0">&hellip;and ' +
           (open - rows.length) + ' more on the Tasks screen.</p>';
    }
  }
  h += '</div></div>';
  box.innerHTML = h;
}
