/* CoreSwift ADMIN console module: dashboard
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ---- Plan payment links (2026-11-08) -------------------------------------
// `plans.checkout_url` is the hosted payment page a buyer is handed to when this
// installation holds no payment-provider key. CoreSwift's plan rows already carry
// four of them, and until this panel existed NO screen in any console showed the
// value or offered a way to set it — so a dead or mistyped link was invisible and
// untouchable while the customer's only plan action was "Request this plan".
// Reads `GET /billing/plans?include_inactive=1` so the OFF-SALE tiers are listed here too
// (measured 2026-11-27: `inbox` and `pro` are `is_active = false`, so the active-only read never
// returned them and no screen in any console listed them). Saves with PATCH
// /billing/plans/{id}, gated on the platform-admin flag — the role-string gate it used to carry
// refused the platform admin with 403, so this panel's Save never once worked.
let FP_PLANS = [];

// ONE definition of "platform operator" for this console, at module scope so the sidebar and the
// tab guard read the SAME answer. The flag is `users.is_platform_admin`, resolved server-side
// (src/auth/platform_admin.rs) and handed to the client in the login payload (top level AND inside
// `team_member`); an ABSENT field means UNKNOWN (a session stored before this shipped) and only
// then is the old role list consulted, so an already-signed-in operator keeps their menu.
function isPlatformUser() {
  const PLATFORM_ROLES = ['agency_admin', 'platform_admin', 'superadmin'];
  return !!(STATE.user && (STATE.user.platform_admin === undefined
    ? PLATFORM_ROLES.indexOf(STATE.user.role) >= 0
    : STATE.user.platform_admin === true));
}

// ── CAN ANYBODY PAY? the operator finally learns it from the dashboard they already open ────────
// CoreSwift has no card checkout: `POST /checkout/create` and its provider webhooks were RETIRED
// 2026-09-25 and no payment provider is in `available_providers`. The ONLY arm a buyer can be
// charged on is a plan's own hosted payment page (`plans.checkout_url`, the console's "Open payment
// page"). So the honest question is not "is there a row" — it is "does any of those pages OPEN?".
// MEASURED 2026-11-11: all four plan links on this install answer 404 to a GET (a real slug and an
// invented one answer identically), so every buyer who pressed Upgrade landed on "No Data Found."
// and nothing told the operator (kanban t_f11f71fb). `GET /api/billing/readiness` answers it from
// the server (`src/billing/readiness.rs`, cached, platform-admin only) because a browser cannot
// probe another origin.
//
// NON-VACUITY: painted ONLY from a SUCCESSFUL read, and never when the blockers are merely
// "unknown" — a slow payment host must not be reported as a shut till. But ONE working page is NOT
// "buyers can pay": every active paid plan needs a page that opens, because the buyer chooses a
// plan and would otherwise meet a dead (or absent) button on the ones that do not. The read lists
// the verdict per plan (`plans[]`, `unpayable_plans`) and this card names them.
async function loadPaymentGap() {
  const box = document.getElementById('payCard');
  if (!box) return;
  if (!isPlatformUser()) return;          // the read is platform-admin only; a tenant never asks
  let r;
  try { r = await API.get('/billing/readiness'); } catch (_) { return; }   // failed read -> no card
  if (!r || typeof r.can_sell !== 'boolean') return;
  // THE SECOND MONEY DOOR (2026-12-06): readiness already answers `visitor_can_pay` — true when a
  // card till works OR the operator has published "how to pay" words on the public price list. A
  // published block means a visitor IS told where to send the money, so this card must not shout
  // "Buyers cannot pay" at an install that takes payment by hand: that was a false alarm the
  // operator could never clear (it read only `can_sell`, the card arm). It becomes a quiet,
  // accurate advisory instead, and the red card stays for the case where NEITHER door is open.
  if (r.can_sell === true) { box.innerHTML = ''; return; }
  if (r.visitor_can_pay === true) {
    box.innerHTML = '<div class="card" data-console="card-checkout-off" style="border-left:4px solid #f59e0b">'
      + '<div style="font-size:13px;color:#475569">Card checkout is off &mdash; buyers are told how to pay from the instructions you published on the price list. '
      + 'Set up a processor whenever you want cards taken automatically.</div>'
      + '<div style="margin-top:8px"><button type="button" class="btn btn-secondary btn-sm" data-open-stripe="1">Set up card payments</button></div></div>';
    const sb = box.querySelector('[data-open-stripe]');
    if (sb) sb.onclick = () => switchTab('integrations');
    return;
  }
  const rows = Array.isArray(r.plans) ? r.plans : [];
  const paid = Number(r.paid_plans) || 0;
  const label = (slug) => {
    const hit = (Array.isArray(FP_PLANS) ? FP_PLANS : []).find(p => String(p.slug) === String(slug));
    if (hit && hit.name) return String(hit.name);
    const s = String(slug || '');
    return s ? s.charAt(0).toUpperCase() + s.slice(1) : 'A plan';
  };
  // THE VERDICT VOCABULARY, PER PLAN (kanban t_d1a19cf8). A plan is buyable when the processor it
  // charges on has PASSED its test connection and has an enabled key. The old reasons (no_link /
  // not_https / dead) belonged to the retired pasted page.
  const of = (reason) => rows.filter(p => p.reason === reason).map(p => label(p.slug));
  const missing = of('no_processor');
  const unusable = of('processor_untested');
  const dead = of('not_configured');
  // The app has a card checkout of its OWN (kanban t_da0e10b9, `src/billing/checkout.rs`): the buyer
  // pays in Stripe from the plan modal and the workspace is switched on when the money lands. It
  // needs ONE thing from the operator — a Stripe secret key pasted in the PLATFORM workspace
  // (`swiftsoftware`) Integration Center — and until this sentence existed the card never said so,
  // so the only fix it named was a hosted payment page. Measured 2026-11-29: readiness answers
  // `stripe_configured: false, card_checkout: false` with 4 of 4 paid plans `no_link`, while
  // `available-providers` already lists `stripe` and the checkout route exists.
  const noCardCheckout = r.card_checkout !== true;
  // THE SECOND DOOR (2026-11-30): the public price list can also carry the operator's own "how to
  // pay" words, and the page hides that block while they are empty. Nothing else on the console
  // says so, so a visitor with no card till and no written instructions has no stated path to pay.
  const noHowToPay = !(r.how_to_pay && r.how_to_pay.written === true);
  // Definitive blockers only. An unknown link is not proof of a dead till.
  if (missing.length + unusable.length + dead.length === 0) { box.innerHTML = ''; return; }
  const parts = [];
  if (missing.length) {
    parts.push('No processor chosen: ' + missing.join(', ') + '. A buyer who picks ' + (missing.length === 1 ? 'that plan' : 'one of those') + ' can only ask you to switch it by hand, so nothing is charged.');
  }
  if (unusable.length) {
    parts.push('Processor not proved: ' + unusable.join(', ') + '. Open Integration Center &rarr; Provider keys, paste the keys and press Test connection, then choose that processor on the plan.');
  }
  if (dead.length) {
    parts.push('Processor has no key: ' + dead.join(', ') + '. The plan names a processor this install cannot charge on, so a buyer pressing Upgrade is refused.');
  }
  if (noCardCheckout) {
    parts.push('Card payments inside the app are not set up: open Integration Center &rarr; Provider keys, paste your Stripe, NMI or Electronic Payments keys in your own SwiftSoftware workspace and press Test connection — then every plan can be bought with a card on the processor it names.');
  }
  if (noHowToPay) {
    parts.push('And the price list does not tell a visitor how to pay either: open Billing → How Customers Pay and write the directions. Until you do, the public pricing page hides that block, so a visitor who wants a paid plan is never told where the money goes.');
  }
  const why = parts.join(' ');
  box.innerHTML = '<div class="card" data-console="payments-closed" data-payment-provider-missing="1" style="border-left:4px solid #dc2626">'
    + '<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">'
    + '<div><div style="font-size:12px;color:#64748b;text-transform:uppercase;letter-spacing:.04em">' + (dead.length || unusable.length || missing.length === paid ? 'Checkout is switched off' : 'Some plans cannot be bought yet') + '</div>'
    + '<div style="font-size:20px;font-weight:800">' + (missing.length === paid ? 'Buyers cannot pay' : 'Not every plan can be bought') + '</div>'
    + '<div style="color:#475569;font-size:13px;margin-top:2px">' + escapeHtml(why) + '</div></div>'
    + '<div style="display:flex;gap:8px;flex-wrap:wrap">'
    + '<button type="button" class="btn btn-primary" data-open-plans="1">Open Plans &amp; Billing</button>'
    + (noCardCheckout ? '<button type="button" class="btn btn-secondary" data-open-stripe="1">Set up card payments</button>' : '')
    // The missing directions live on their OWN screen, not on Plans & Billing; a card that only said
    // "open Billing → How Customers Pay" made the operator hunt for it. This door goes straight there.
    + (noHowToPay ? '<button type="button" class="btn btn-secondary" data-open-howpay="1">Write how customers pay</button>' : '')
    + '</div></div></div>';
  const btn = box.querySelector('[data-open-plans]');
  if (btn) btn.onclick = () => switchTab('billing');
  const sbtn = box.querySelector('[data-open-stripe]');
  if (sbtn) sbtn.onclick = () => switchTab('integrations');
  const hbtn = box.querySelector('[data-open-howpay]');
  if (hbtn) hbtn.onclick = () => switchTab('how-customers-pay');
}
// ── WHO ASKED TO BUY, AND IS NOBODY LOOKING? (2026-12-06) ───────────────────────────────────────
// A customer pressing "Request this plan" files a row the operator must act on by hand — the
// request is the ONLY way a paid plan is sold while no card till exists. Until now that demand
// lived on one tab and in an email: if the mail bounced or the tab was never opened, a buyer's ask
// sat unseen on the dashboard the operator opens every day. This card reads the operator queue and
// says how many asks are still OPEN (`queue_status === 'open'`; `contacted` means somebody is on
// it, `closed` needs nothing).
//
// NON-VACUITY: painted only from a SUCCESSFUL read, never from a failed one (a 500 must not claim
// "no customers are waiting"), and an empty queue clears the card rather than showing a zero.
async function loadPlanAsks() {
  const box = document.getElementById('askCard');
  if (!box) return;
  if (!isPlatformUser()) return;          // the queue is platform-admin only
  let r;
  try { r = await API.get('/v1/admin/plan-requests'); } catch (_) { return; }   // failed read -> no card
  const items = Array.isArray(r && r.items) ? r.items : null;
  if (!items) return;
  // THE OPERATOR'S OWN WORKSPACE IS NOT A CUSTOMER (2026-12-06). The largest single source of plan
  // requests on this fleet is the operator testing the buy door himself — the same self-noise that
  // made every lead in his own workspace mail him. His ask is a real row (the demand record stays),
  // but counting it here would tell him "1 customer asked to buy" about himself and send him looking
  // for a buyer who does not exist. So an ask from THIS console's own workspace is left out of the
  // count; if it is the only one, the card stays away.
  const myWorkspace = String((STATE.user && STATE.user.account_id) || '');
  const open = items.filter(it => it
    && String(it.queue_status || '').toLowerCase() === 'open'
    && (!myWorkspace || String(it.tenant_id || '') !== myWorkspace));
  if (!open.length) { box.innerHTML = ''; return; }
  const rows = open.slice(0, 3).map(it => {
    const plan = String(it.plan_name || it.plan_slug || 'a plan');
    const ws = String(it.tenant_name || it.contact_email || 'a workspace');
    const amount = (typeof it.requested_price === 'number' && isFinite(it.requested_price))
      ? ' — $' + it.requested_price.toFixed(2) + (String(it.requested_billing_cycle || '').toLowerCase() === 'yearly' ? '/yr' : '/mo')
      : '';
    return '<li style="margin:2px 0">' + escapeHtml(plan) + ' &mdash; ' + escapeHtml(ws) + escapeHtml(amount) + '</li>';
  }).join('');
  const more = open.length > 3 ? '<div style="font-size:12px;color:#64748b;margin-top:2px">and ' + (open.length - 3) + ' more</div>' : '';
  box.innerHTML = '<div class="card" data-console="plan-asks-waiting" style="border-left:4px solid #2563eb">'
    + '<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">'
    + '<div><div style="font-size:12px;color:#64748b;text-transform:uppercase;letter-spacing:.04em">Buy-intent waiting</div>'
    + '<div style="font-size:20px;font-weight:800">' + open.length + (open.length === 1 ? ' customer asked to buy' : ' customers asked to buy') + '</div>'
    + '<ul style="margin:6px 0 0;padding-left:18px;color:#475569;font-size:13px">' + rows + '</ul>' + more + '</div>'
    + '<div><button type="button" class="btn btn-primary" data-open-asks="1">Review requests</button></div>'
    + '</div></div>';
  const btn = box.querySelector('[data-open-asks]');
  if (btn) btn.onclick = () => switchTab('plan-requests');
}
TAB_RENDERERS['dashboard'] = () => {
    return pageHeader('Dashboard', 'Overview of your CRM performance') +
    '<div class="stats-grid" id="statsGrid"><div class="loading-wrap"><div class="spinner"></div> Loading stats...</div></div>' +
    '<div id="payCard"></div>' +
    '<div id="askCard"></div>' +
    '<div id="dashboardExtra"></div>';
  };

// Open pipeline: the money still in play, and how many deals carry it. Every tile on this screen
// names its own source, and this one's is GET /api/deals/report — whose per-pipeline `reporting`
// block is ALREADY converted to the workspace's reporting currency (`unconverted_count` names any
// deal that had no rate). One number per currency, never dollars added to euros (David, 2026-11-20).
// Returns null when the route did not answer, so the tile paints '—' rather than a fabricated 0.
function dashOpenTotals(report) {
  if (!report || !Array.isArray(report.reports)) return null;
  const fmt = function (v, cur) {
    if (!isFinite(v)) return '—';
    if (!cur) return v.toLocaleString(undefined, { maximumFractionDigits: 2 });
    try { return v.toLocaleString(undefined, { style: 'currency', currency: cur, maximumFractionDigits: 2 }); }
    catch (_) { return cur + ' ' + v.toLocaleString(undefined, { maximumFractionDigits: 2 }); }
  };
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
    ? keys.map(function (c) { return fmt(byCur[c], c); }).join(' + ')
    : fmt(keys.length ? byCur[keys[0]] : 0, keys.length ? keys[0] : '');
  return { deals: deals, text: text, unconverted: unconverted };
}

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
          { icon:'💰', label:'Won Deal Value', value: money(stats && stats.total_revenue) },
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
    } catch(e) {
      statsGridEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Dashboard stats unavailable: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
    // CAN ANYBODY PAY? (kanban t_f11f71fb, 2026-11-11) — see loadPaymentGap() below.
    loadPaymentGap();
    // WHO ASKED TO BUY — see loadPlanAsks() above.
    loadPlanAsks();
  };
