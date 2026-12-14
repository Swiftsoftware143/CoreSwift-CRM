/* CoreSwift ADMIN console module: plan-requests
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── Plan requests (kanban t_42872c18) ─────────────────────────────────────────────────────────────
// The fleet contract (/opt/swift/docs/plan-request-queue-contract-2026-11-27.md) is THREE states:
// open -> contacted -> closed. CoreSwift stores its own words (open / pending / closed) and the
// server reports the canonical one back as `queue_status`, so this screen never invents a fourth.
const PLAN_REQUEST_STATES = [
  { key: 'open', label: 'Open' },
  { key: 'contacted', label: 'Contacted' },
  { key: 'closed', label: 'Closed' }
];

function planRequestStateLabel(state) {
  const hit = PLAN_REQUEST_STATES.filter(s => s.key === state)[0];
  return hit ? hit.label : 'Open';
}
function planRequestBadgeClass(state) {
  return state === 'closed' ? 'badge-success' : state === 'contacted' ? 'badge-warning' : 'badge-error';
}

async function loadPlanRequestsTab() {
  const wrap = document.getElementById('planRequestsWrap');
  if (!wrap) return;
  wrap.innerHTML = '<div style="text-align:center;padding:32px;color:var(--text-muted)">Loading plan requests\u2026</div>';
  try {
    const resp = await API.get('/v1/admin/plan-requests');
    const rows = Array.isArray(resp) ? resp : ((resp && (resp.items || resp.plan_requests)) || []);
    const counts = { open: 0, contacted: 0, closed: 0 };
    rows.forEach(function (r) {
      const k = PLAN_REQUEST_STATES.some(function (s) { return s.key === r.queue_status; })
        ? r.queue_status : 'open';
      counts[k] += 1;
    });
    const summary = '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:14px">' +
      PLAN_REQUEST_STATES.map(function (s) {
        return '<div style="flex:1;min-width:140px;background:var(--bg-card);border:1px solid var(--border);' +
          'border-radius:10px;padding:12px 16px"><div style="font-size:12px;color:var(--text-muted);' +
          'text-transform:uppercase;letter-spacing:.04em">' + s.label + '</div>' +
          '<div style="font-size:22px;font-weight:700">' + counts[s.key] + '</div></div>';
      }).join('') + '</div>';
    if (!rows.length) {
      wrap.innerHTML = summary + card('Requests',
        '<p style="color:var(--text-secondary);margin:0">No plan requests yet. A workspace asking for a ' +
        'plan from its console \u2014 or picking one at signup \u2014 lands here, with the plan it asked for.</p>');
      return;
    }
    const body = rows.map(function (r) {
      const state = PLAN_REQUEST_STATES.some(function (s) { return s.key === r.queue_status; })
        ? r.queue_status : 'open';
      const pressed = PLAN_REQUEST_STATES.filter(function (s) { return s.key === state; })[0];
      const buttons = PLAN_REQUEST_STATES.map(function (s) {
        if (s.key === state) {
          return '<span class="badge badge-muted" title="This is the state the request is in">' +
            escapeHtml(s.label) + '</span>';
        }
        return '<button class="btn btn-ghost btn-xs" data-ops="plan-request-' + s.key +
          '" onclick="setPlanRequestState(\'' + escapeHtmlAttr(r.id) + '\',\'' + s.key +
          '\',this)">Mark ' + escapeHtml(s.label) + '</button>';
      }).join(' ');
      // ONE PRESS FROM "a workspace asked to buy" TO THE PLAN SEATED (2026-11-30).
      // This queue is the money path on an install with no self-serve checkout: the customer's own
      // plan ask lands here, and until now the row could only be MARKED (open / contacted / closed).
      // Closing a request applies nothing, so an operator could tick "Closed" and leave a paying
      // customer on Free — the sibling tickets queue already carries this action (seatPlanFromTicket),
      // this one did not. The plan and the workspace come from the ROW itself; the write is the same
      // PUT /api/admin/tenants/{id}/plan the tenant-plan panel uses, so this button can never seat a
      // plan that panel could not, and it refuses to move a workspace DOWN: an ask for a tier the
      // account has already reached is closed neutrally, with no plan write at all.
      const seatBtn = (r.tenant_id && r.plan_slug && r.plan_on_sale !== false && state !== 'closed')
        ? '<button class="btn btn-primary btn-xs" data-ops="plan-request-seat" onclick="seatPlanRequest(\''
          + escapeHtmlAttr(r.id) + '\',\'' + escapeHtmlAttr(r.tenant_id) + '\',\''
          + escapeHtmlAttr(r.plan_slug) + '\',this,\''
          + escapeHtmlAttr(String(r.requested_billing_cycle || 'monthly')) + '\')">Seat this plan</button> '
        : '';
      // NO WORKSPACE YET: the request came from someone with no account (the public $1 Inbox form,
      // or a signup that asked for a plan before confirming). "Seat this plan" needs a tenant; this
      // button MINTS one through the shared writer and mails the sign-in, then marks the ask contacted.
      const mintBtn = (!r.tenant_id && r.contact_email)
        ? '<button class="btn btn-primary btn-xs" data-ops="plan-request-mint" onclick="createWorkspaceForRequest(\'' +
          escapeHtmlAttr(r.id) + '\',\'' + escapeHtmlAttr(r.contact_email) + '\',\'' +
          escapeHtmlAttr(r.requested_by || '') + '\',this)">Create their workspace</button> '
        : '';
      const actions = mintBtn + seatBtn + buttons;
      return [
        escapeHtml(r.tenant_name || 'Signup \u2014 no workspace yet'),
        escapeHtml(r.requested_by || '\u2014') + selfRequestChip(r),
        '<strong>' + escapeHtml(r.plan_name || r.plan_slug || '\u2014') + '</strong>' +
          (r.plan_slug ? '<div style="font-size:11px;color:var(--text-muted)">' + escapeHtml(r.plan_slug) + '</div>' : '') +
          // WHAT THE ASK IS WORTH (2026-12-03; interval added 2026-12-05). The operator decides the
          // sale on this row, and the amount the customer pressed belongs beside the plan's name —
          // as an ANNUAL figure when they pressed "Request yearly", not the monthly price with the
          // real interval buried in the note. `requested_price` comes from the plan's own row for
          // the interval asked at; the monthly price remains the fallback for older rows.
          (typeof r.requested_price === 'number' && r.requested_price > 0
            ? '<div style="font-size:11px;color:var(--text-secondary)">$' + r.requested_price.toFixed(2) +
              (String(r.requested_billing_cycle || '') === 'yearly' ? '/yr' : '/mo') + '</div>'
            : (typeof r.plan_price_monthly === 'number' && r.plan_price_monthly > 0
              ? '<div style="font-size:11px;color:var(--text-secondary)">$' + r.plan_price_monthly.toFixed(2) + '/mo</div>'
              : '')) +
          // A request for a plan NOT on sale yet cannot be seated and cannot be charged; say so on
          // the row instead of letting the operator discover it at the seat step.
          (r.plan_on_sale === false
            ? '<div style="font-size:11px;color:#f59e0b;font-weight:600">Not on sale yet, waiting list</div>'
            : '') +
          // The requester's own words, collapsed so a long body cannot swamp the table.
          (r.note
            ? '<details style="margin-top:4px"><summary style="cursor:pointer;font-size:11px;color:var(--text-secondary)">the request in their words</summary>' +
              '<div style="font-size:11px;color:var(--text-secondary);max-width:380px;white-space:pre-wrap;margin-top:4px">' +
              escapeHtml(String(r.note)) + '</div></details>'
            : ''),
        // THE PLAN THEY ARE ON ALREADY (2026-12-03). Read from the workspace's own active
        // `tenant_plans` row — the row the resolver and Billing & Plans read — so an upgrade and a
        // request for a tier the account has already reached are two different answers on sight,
        // before the operator presses Seat. A request with no workspace has nothing to show.
        (r.tenant_id
          ? (r.current_plan_name
              ? '<span class="badge badge-muted" title="' + escapeHtmlAttr(r.current_plan_slug || '') + '">' + escapeHtml(r.current_plan_name) + '</span>'
              : '<span class="badge badge-muted" title="this workspace has no plan row">no plan</span>')
          : '<span style="color:var(--text-muted)">\u2014</span>'),
        '<span class="badge ' + planRequestBadgeClass(state) + '">' + escapeHtml(planRequestStateLabel(state)) + '</span>',
        escapeHtml(r.created_at ? new Date(r.created_at).toLocaleString() : '\u2014'),
        actions
      ];
    });
    wrap.innerHTML = summary + dataTable(
      ['Workspace', 'Requested by', 'Plan', 'They\u2019re on', 'State', 'Filed', 'Set state'], body,
      'No plan requests yet.');
  } catch (e) {
    wrap.innerHTML = card('Requests',
      '<p style="color:var(--text-secondary);margin:0">The queue could not be read: ' +
      escapeHtml(planGateText(e)) + '</p>');
  }
}

// One press writes ONE of the three canonical states. The server translates to this app's own word
// (contacted -> 'pending', closed -> 'closed') and answers the row back with both, so the reload
// below shows what the database really holds, never what the button hoped.
async function setPlanRequestState(id, state, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Saving\u2026'; }
  try {
    const row = await API.patch('/v1/admin/plan-requests/' + encodeURIComponent(id), { status: state });
    toast('Plan request is now ' + planRequestStateLabel((row && row.queue_status) || state), 'success');
  } catch (e) {
    toast('Could not change it: ' + planGateText(e), 'error');
  }
  await loadPlanRequestsTab();
}

// SEAT THE PLAN THE REQUEST ASKS FOR, then close the request — one press, one decision.
// Every value is taken from the ROW (the workspace it was filed from and the plan it names); the
// operator still confirms, because a plan change is a sale. The guard that matters is the
// downgrade guard: the queue carries no price, so the workspace's CURRENT plan is read from the
// server's own resolution (`GET /api/admin/tenants/{id}/entitlements`) and compared on the price
// the catalogue carries. A workspace already at or above the asked tier is closed with a neutral
// status and its plan is NOT touched — closing a stale request must never demote a customer who
// has since moved higher.
async function seatPlanRequest(id, tenantId, planSlug, btn, cycle) {
  if (!id || !tenantId || !planSlug) return;
  const billingCycle = String(cycle || '') === 'yearly' ? 'yearly' : 'monthly';
  const cycleWord = billingCycle === 'yearly' ? 'yearly (one charge for twelve months)' : 'monthly';
  if (btn) { btn.disabled = true; btn.textContent = 'Seating\u2026'; }
  try {
    const plans = famList(await API.get('/billing/plans'), 'plans');
    const priceOf = function (slug) {
      const p = plans.find(function (x) { return String(x.slug) === String(slug); });
      return p ? Number(p.price_monthly || 0) : null;
    };
    const wanted = plans.find(function (x) { return String(x.slug) === String(planSlug); });
    const wantedName = wanted ? (wanted.name || wanted.slug) : planSlug;
    // THE AMOUNT THE CUSTOMER PRESSED (migration 262): a yearly ask is seated at the annual price,
    // and the sentence the operator confirms names that amount rather than the monthly one.
    const wantedCyclePrice = wanted
      ? Number(billingCycle === 'yearly' ? (wanted.price_yearly || 0) : (wanted.price_monthly || 0))
      : 0;

    let current = null;
    try {
      const e = await API.get('/admin/tenants/' + encodeURIComponent(tenantId) + '/entitlements');
      current = (e && e.plan) || null;
    } catch (_) { current = null; }

    if (current && String(current.slug || '') === String(planSlug)) {
      // SAME TIER, POSSIBLY A DIFFERENT INTERVAL. Closing here would silently drop an annual ask
      // from a workspace that is only on the monthly price of the same plan, so the interval is
      // written (the plan itself does not move) and the request is then closed.
      await API.put('/admin/tenants/' + encodeURIComponent(tenantId) + '/plan',
        { plan_slug: planSlug, billing_cycle: billingCycle });
      await API.patch('/v1/admin/plan-requests/' + encodeURIComponent(id), { status: 'closed' });
      toast('Already on ' + (current.name || wantedName) + ' \u2014 billing interval set to '
        + cycleWord + ', request closed.', 'success');
      await loadPlanRequestsTab();
      return;
    }
    const curPrice = current ? priceOf(current.slug) : null;
    const wantPrice = priceOf(planSlug);
    if (curPrice !== null && wantPrice !== null && wantPrice <= curPrice) {
      await API.patch('/v1/admin/plan-requests/' + encodeURIComponent(id), { status: 'closed' });
      toast('That workspace is already on ' + (current.name || current.slug) + ', which is at or above ' +
        wantedName + ' — closed the request without changing its plan.', 'success');
      await loadPlanRequestsTab();
      return;
    }
    if (!window.confirm('Seat the ' + wantedName + ' plan on this workspace at the '
      + (wantedCyclePrice > 0 ? '$' + wantedCyclePrice.toFixed(2) + (billingCycle === 'yearly' ? '/yr' : '/mo') + ' ' : '')
      + cycleWord + ' interval?\n\nNothing is charged here — this only changes the plan the account is on, and it closes the request.')) {
      if (btn) { btn.disabled = false; btn.textContent = 'Seat this plan'; }
      return;
    }
    const r = await API.put('/admin/tenants/' + encodeURIComponent(tenantId) + '/plan',
      { plan_slug: planSlug, billing_cycle: billingCycle });
    const got = (r && r.plan && (r.plan.name || r.plan.slug)) || wantedName;
    await API.patch('/v1/admin/plan-requests/' + encodeURIComponent(id), { status: 'closed' });
    toast('Seated on ' + got + ' (' + cycleWord + ') — the request is closed.', 'success');
    await loadPlanRequestsTab();
  } catch (e) {
    toast('Could not seat the plan: ' + planGateText(e), 'error');
    if (btn) { btn.disabled = false; btn.textContent = 'Seat this plan'; }
  }
}

// ONE PRESS FROM "a customer asked for a plan" TO A WORKSPACE THEY CAN SIGN IN TO (2026-12-01).
// The queue could MARK and SEAT a request but never CREATE the customer's workspace, so the promise
// the $1 Inbox page makes ("the team sets the mailbox up and emails the sign-in") had no door in this
// console. Both helpers call POST /api/admin/workspaces, whose mint is the SAME writer the public
// signup and the tag door use, and they report whether the sign-in mail was actually queued.
async function mintWorkspace(name, email) {
  const body = { name: String(name || '').trim(), email: String(email || '').trim() };
  if (!body.name) throw new Error('Enter the workspace / customer name.');
  if (!body.email) throw new Error('Enter the customer email address — the sign-in is mailed there.');
  const res = await API.post('/admin/workspaces', body);
  return res || {};
}

function workspaceMintSentence(r) {
  if (!r || !r.account_id) return 'That did not go through — no workspace was created.';
  const plan = r.plan_slug || 'free';
  return r.credentials_emailed
    ? 'Workspace "' + (r.tenant_name || '') + '" created on the ' + plan + ' plan. We emailed ' + (r.login_email || '') + ' a single-use link to choose their password.'
    : 'Workspace "' + (r.tenant_name || '') + '" created on the ' + plan + ' plan, but the email carrying the set-password link could NOT be sent (outbound mail is stopped). Use Forgot password? on the sign-in page once sending is switched back on.';
}

async function createWorkspaceForRequest(requestId, email, nameHint, btn) {
  if (btn) btn.disabled = true;
  try {
    const r = await mintWorkspace(nameHint || String(email || '').split('@')[0], email);
    let note = workspaceMintSentence(r);
    if (r && r.account_id) {
      try {
        await API.patch('/v1/admin/plan-requests/' + encodeURIComponent(requestId), { status: 'contacted' });
        note += ' The request is marked as contacted — assign the paid plan once payment is received.';
      } catch (e2) { /* the workspace exists; the queue can be marked by hand */ }
    }
    alert(note);
    await loadPlanRequestsTab();
  } catch (e) {
    alert(planGateText(e));
  } finally {
    if (btn) btn.disabled = false;
  }
}
TAB_RENDERERS['plan-requests'] = () => {
    return pageHeader('Plan Requests',
      'Every workspace asking for a plan \u2014 filed at signup or from the customer console. Three states: Open, Contacted, Closed.',
      '<button class="btn btn-secondary btn-sm" onclick="loadPlanRequestsTab()">\uD83D\uDD04 Reload</button>') +
    '<div id="planRequestsWrap"><div class="loading-wrap"><div class="spinner"></div> Loading plan requests...</div></div>';
  };

TAB_LOADERS['plan-requests'] = async () => { await loadPlanRequestsTab(); };
function selfRequestChip(r){try{var u=JSON.parse(localStorage.getItem("crm_user")||"null")||{};var me=String(u.email||"").toLowerCase(),them=String(r&&r.contact_email||"").toLowerCase();if(me&&them&&me===them)return ' <span class="badge badge-muted" title="This request came from your own workspace - no customer is waiting">Your own request</span>';if(them&&(/(^|@)(example\.(invalid|com|test)|test\.com|x\.com)$/.test(them)||/^(probe-|canary-|bounce\+|verify)/.test(them)||/probe|canary|synthetic|smoke test|test farm/.test(String(r&&r.requested_by||"").toLowerCase())))return ' <span class="badge badge-muted" title="A test identity - no customer is waiting">Test identity</span>'}catch(e){}return ""}
