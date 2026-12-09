/* CoreSwift ADMIN console module: billing
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ONE feature shape for every plan card in this shell. GET /api/billing/plans returns each plan's
// `features` as a JSONB OBJECT ({"max_contacts":100,"api_access":true, …}) — NOT a list — so
// (p.features || []).slice(0, 6) threw "slice is not a function" and no plan card could paint.
// Show what the plan really enables (true) or sizes (a positive number); a plain array is still
// honoured for a plan that stores a list.
// A plan card is read by a BUYER, so the JSONB object in `plans.features` is translated into plain
// English ONCE, here, for both shells (the tenant's Compare Plans card and the admin Billing tab).
// It used to print the machine key itself — "max users (1)", "api calls per day (100)",
// "account health monitoring" — with a ✓ in front of a LIMIT, which reads as a benefit. A ceiling
// now reads as a ceiling ("Up to 100 contacts"), a module reads in the words the console itself
// uses ("Support tickets"), and the numbers a buyer compares first come first.
const PLAN_NUM = (n) => Number(n).toLocaleString('en-US');
const PLAN_FEATURE_COPY = {
  max_contacts: (n) => 'Up to ' + PLAN_NUM(n) + ' contacts',
  max_users: (n) => (n === 1 ? '1 user' : 'Up to ' + PLAN_NUM(n) + ' users'),
  campaigns: () => 'Email campaigns',
  catch_all: () => 'Catch-all mailboxes',
  email_templates: () => 'Email templates',
  support_tickets: () => 'Support tickets',
  ai_enabled: () => 'AI assistant',
  automation_enabled: () => 'Automation rules',
  private_email: () => 'Your own private email domain',
  agency_workspace: () => 'Agency workspace',
  pipelines: (n) => (n === 1 ? '1 pipeline' : 'Up to ' + PLAN_NUM(n) + ' pipelines'),
  integrations: (n) => (n === 1 ? '1 integration' : 'Up to ' + PLAN_NUM(n) + ' integrations'),
  email_domains: (n) => (n === 1 ? '1 email domain' : 'Up to ' + PLAN_NUM(n) + ' email domains'),
  email_mailboxes: (n) => (n === 1 ? '1 mailbox' : 'Up to ' + PLAN_NUM(n) + ' mailboxes'),
  max_widgets: (n) => (n === 1 ? '1 website widget' : 'Up to ' + PLAN_NUM(n) + ' website widgets'),
  storage_gb: (n) => (n < 1 ? Math.round(n * 1000) + ' MB' : PLAN_NUM(n) + ' GB') + ' of file storage',
  api_calls_per_day: (n) => PLAN_NUM(n) + ' API calls a day',
  email_history_days: (n) => 'Up to ' + PLAN_NUM(n) + ' days of email history',
  onboarding_checklists: () => 'Onboarding checklists',
  account_health_monitoring: () => 'Account health monitoring',
};
// Three numbers, then the modules that actually differ between plans, then the remaining ceilings:
// six lines have to carry the whole comparison, so the top of the card is the part a buyer decides on.
const PLAN_FEATURE_ORDER = ['max_contacts', 'max_users', 'pipelines', 'ai_enabled', 'automation_enabled',
  'campaigns', 'catch_all', 'email_templates', 'support_tickets', 'private_email', 'agency_workspace',
  'integrations', 'email_domains', 'email_mailboxes', 'max_widgets', 'storage_gb',
  'api_calls_per_day', 'email_history_days', 'onboarding_checklists', 'account_health_monitoring'];

function planFeatureKeyLabel(k) {
  const s = String(k).replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function planFeatureList(raw) {
  if (Array.isArray(raw)) {
    return raw.slice(0, 6).map(f => (typeof f === 'string' ? f : (f && (f.name || f.key)) || '')).filter(Boolean);
  }
  if (!raw || typeof raw !== 'object') return [];
  // false / 0 / null means the plan does NOT include it: printing a ✓ there is a promise the app
  // does not keep, so those keys stay off the card entirely.
  const say = (k) => {
    const v = raw[k];
    if (v === true) return PLAN_FEATURE_COPY[k] ? PLAN_FEATURE_COPY[k]() : planFeatureKeyLabel(k);
    if (typeof v === 'number' && v > 0) {
      return PLAN_FEATURE_COPY[k] ? PLAN_FEATURE_COPY[k](v) : planFeatureKeyLabel(k) + ' (' + PLAN_NUM(v) + ')';
    }
    return null;
  };
  const known = PLAN_FEATURE_ORDER.filter(k => Object.prototype.hasOwnProperty.call(raw, k)).map(say).filter(Boolean);
  const rest = Object.keys(raw)
    .filter(k => PLAN_FEATURE_ORDER.indexOf(k) === -1)
    .map(say).filter(Boolean);
  return known.concat(rest).slice(0, 6);
}
// A plan's PRICE, on both terms. Every CoreSwift row carries a real `price_yearly` (measured live
// 2026-11-10: Starter 290, Pro 290, Professional 790, Enterprise 1990, Agency 1490) yet every place
// this console painted a price hard-coded "/mo" -- so an operator could not read the yearly figure a
// customer is charged on any screen, and a plan priced yearly only read "$0/mo". One renderer, three
// call sites, so the operator pane and the customer comparison can never disagree.
function planPriceHtml(p, compact) {
  const monthly = (p && p.price_monthly !== null && p.price_monthly !== undefined && p.price_monthly !== '')
    ? p.price_monthly : ((p && p.price) || 0);
  const yearly = Number((p && p.price_yearly) || 0);
  const term = yearly > 0
    ? '<span class="plan-term" data-plan-yearly="' + escapeHtml(String(yearly)) + '"' +
      (compact ? ' style="margin-left:6px"' : ' style="display:block;font-size:.8rem;margin-top:2px;color:var(--text-secondary)"') +
      '>$' + escapeHtml(String(yearly)) + ' billed yearly</span>'
    : '';
  if (compact) return '$' + escapeHtml(String(monthly)) + '/mo' + term;
  return '<div class="plan-price">$' + escapeHtml(String(monthly)) + '<span>/mo</span>' + term + '</div>';
}
// ── Recurring revenue: the operator's MRR / ARR read ─────────────────────────
// GET /api/billing/revenue (platform-admin only, src/billing/revenue.rs) shipped with NO caller, so
// the one number this business is worth per month could not be read from any screen — the Revenue
// group's only tab was a plan list. This card is that read. Every figure comes from the server: the
// monthly price a subscription actually bills (a yearly plan divided by twelve), its own/portfolio/
// probe buckets kept OUT of MRR, and past-due seats named as owed rather than taken.
async function loadRevenueCard() {
  const el = document.getElementById('revCard');
  if (!el) return;
  const money = function (cents) {
    return '$' + (Number(cents || 0) / 100).toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  };
  try {
    const d = await API.get('/billing/revenue');
    const mrr = Number(d.mrr_cents || 0), arr = Number(d.arr_cents || 0);
    let h = '<div class="stats-grid">' +
      '<div class="stat-card" data-revenue-mrr="' + escapeHtml(String(mrr)) + '"><div class="stat-value">' + escapeHtml(money(mrr)) +
      '</div><div class="stat-label">MRR &mdash; billed each month</div></div>' +
      '<div class="stat-card" data-revenue-arr="' + escapeHtml(String(arr)) + '"><div class="stat-value">' + escapeHtml(money(arr)) +
      '</div><div class="stat-label">ARR &mdash; a year at this rate</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + escapeHtml(String(d.paying_customers || 0)) +
      '</div><div class="stat-label">Paying customers</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + escapeHtml(String(d.customers_on_free || 0)) +
      '</div><div class="stat-label">On the free plan</div></div>' +
      '</div>';
    const byPlan = d.by_plan || [];
    if (byPlan.length) {
      h += '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;margin-top:14px">' +
        '<thead><tr><th style="text-align:left;padding:6px">Plan</th><th style="text-align:right;padding:6px">Customers</th>' +
        '<th style="text-align:right;padding:6px">MRR</th><th style="text-align:right;padding:6px">Share</th></tr></thead><tbody>' +
        byPlan.map(function (p) {
          return '<tr><td style="padding:6px;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(p.name || p.slug) + '</td>' +
            '<td style="padding:6px;text-align:right;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(String(p.workspaces || 0)) + '</td>' +
            '<td style="padding:6px;text-align:right;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(money(p.mrr_cents)) + '</td>' +
            '<td style="padding:6px;text-align:right;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(String(p.share_pct || 0)) + '%</td></tr>';
        }).join('') + '</tbody></table></div>';
    } else {
      h += '<p class="form-hint" style="margin-top:12px">No paid customer subscription is active yet, so nothing is billed. A plan request from a workspace arrives in <strong>Plan Requests</strong>; switching it on there starts the clock.</p>';
    }
    const atRisk = d.at_risk || [];
    if (atRisk.length) {
      h += '<p style="color:var(--warning,#f59e0b);margin-top:12px" data-revenue-at-risk="' + escapeHtml(String(atRisk.length)) + '"><strong>' +
        escapeHtml(String(atRisk.length)) + ' past due:</strong> ' +
        atRisk.map(function (r) { return escapeHtml(r.name || r.workspace) + ' (' + escapeHtml(money(r.monthly_cents)) + '/mo)'; }).join(', ') +
        ' &mdash; owed, not taken, so not counted above.</p>';
    }
    const own = Number(d.own_workspaces || 0);
    h += '<p class="form-hint" style="margin-top:12px" data-revenue-own="' + escapeHtml(String(own)) + '"><strong>Your own ' +
      escapeHtml(String(own)) + ' workspace(s) are not in this figure.</strong> At their plan prices they would add ' +
      escapeHtml(money(d.own_seats_cents)) + '/mo; the platform workspace, portfolio companies and test rows are counted apart so ' +
      'this number is only money a customer pays.' +
      (Number(d.trials || 0) ? ' ' + escapeHtml(String(d.trials)) + ' workspace(s) on trial bill nothing yet.' : '') +
      (Number(d.test_workspaces || 0) ? ' ' + escapeHtml(String(d.test_workspaces)) + ' test row(s) are excluded.' : '') + '</p>' +
      '<p class="form-hint">' + escapeHtml(d.note || '') + '</p>';
    el.innerHTML = card('Recurring revenue', h);
  } catch (e) {
    el.innerHTML = card('Recurring revenue', '<p style="color:var(--text-secondary)">Could not read the recurring figure: ' +
      escapeHtml(e && e.message ? e.message : String(e)) + '</p>');
  }
}

// ── How a buyer pays: the operator's own words (2026-12-09) ────────────────────────────────────
// `GET/PUT /api/admin/billing-settings` (src/admin_actions/billing_settings.rs) shipped with NO
// caller anywhere in this console, so the ONE door that lets this install take money while no card
// processor is connected could not be opened from any screen: readiness answered
// `payment_path: "none"`, `can_sell: false`, and the dashboard warned "Buyers cannot pay" with
// nothing to click. The words written here are published on the public price list
// (billing::public_list_plans) — and this card re-reads readiness after every save, so it states
// the live fact instead of claiming success while buyers still see nothing.
async function loadPaymentInstructionsCard() {
  const el = document.getElementById('payInstrCard');
  if (!el) return;
  const payStateLine = (written) => written
    ? '<strong>Buyers can pay.</strong> A visitor on the price list is shown the words below, so a plan can be sold even with no card processor connected.'
    : '<strong>Buyers cannot pay yet.</strong> No card processor is connected and nothing is written below, so a visitor is shown no way to send the money.';
  let d = {};
  try {
    d = await API.get('/admin/billing-settings');
  } catch (e) {
    el.innerHTML = card('How a buyer pays', '<p style="color:var(--text-secondary)">Could not read the saved payment words: ' + escapeHtml((e && e.message) || String(e)) + '</p>');
    return;
  }
  let ready = null;
  try { ready = await API.get('/billing/readiness'); } catch (_) {}
  const written = !!(ready && ready.how_to_pay && ready.how_to_pay.written) || !!String(d.payment_instructions || '').trim();
  const stateLine = payStateLine(written);
  el.innerHTML = card('How a buyer pays',
    '<p class="form-hint" data-pay-state>' + stateLine + '</p>' +
    '<div class="form-group"><label for="payInstrText">Payment instructions shown to buyers</label>' +
    '<textarea id="payInstrText" rows="6" maxlength="' + escapeHtml(String(d.max_length || 2000)) + '" data-pay-instr placeholder="For example: how to pay by bank transfer, invoice or PayPal, and who to contact.">' + escapeHtml(String(d.payment_instructions || '')) + '</textarea>' +
    '<p class="form-hint">These exact words appear on the public price list beside every paid plan. Leave them empty to show nothing.</p></div>' +
    '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
    '<button class="btn btn-primary btn-sm" id="payInstrSave">Save payment words</button>' +
    '<button class="btn btn-ghost btn-sm" id="payInstrClear">Clear</button>' +
    '<span class="form-hint" id="payInstrStatus" data-pay-status></span></div>');
  const ta = document.getElementById('payInstrText');
  const st = document.getElementById('payInstrStatus');
  const save = async (val) => {
    if (st) st.textContent = 'Saving...';
    try {
      const r = await API.put('/admin/billing-settings', { payment_instructions: val });
      const set = !!(r && r.payment_instructions_set);
      let live = null;
      try { live = await API.get('/billing/readiness'); } catch (_) {}
      const canPay = !!(live && live.can_sell);
      const stateEl = document.querySelector('#payInstrCard [data-pay-state]');
      if (stateEl) stateEl.innerHTML = payStateLine(set);
      if (st) {
        st.textContent = set
          ? (canPay ? 'Saved — buyers can pay: the price list now shows these words.' : 'Saved, but readiness still reports buyers cannot pay — check the words are not blank.')
          : 'Cleared — buyers are shown no payment instructions.';
      }
      toast(set ? (canPay ? 'Buyers can pay now' : 'Payment words saved') : 'Payment words cleared', set && canPay ? 'success' : 'info');
    } catch (e) {
      if (st) st.textContent = 'Could not save: ' + escapeHtml((e && e.message) || String(e));
    }
  };
  const saveBtn = document.getElementById('payInstrSave');
  const clearBtn = document.getElementById('payInstrClear');
  if (saveBtn) saveBtn.onclick = () => save(String((ta && ta.value) || ''));
  if (clearBtn) clearBtn.onclick = () => { if (ta) ta.value = ''; save(''); };
}

TAB_RENDERERS['billing'] = () => {
    return pageHeader('Billing & Plans', 'Manage subscription plans and pricing') +
    '<div id="revCard"><div class="loading-wrap"><div class="spinner"></div> Reading the recurring figure...</div></div>' +
    '<div id="payInstrCard"><div class="loading-wrap"><div class="spinner"></div> Reading how a buyer pays...</div></div>' +
    '<div id="plansContent"><div class="loading-wrap"><div class="spinner"></div> Loading plans...</div></div>';
  };

TAB_LOADERS['billing'] = async () => {
    await loadRevenueCard();
    await loadPaymentInstructionsCard();
    const plansContentEl = document.getElementById('plansContent');
    if (!plansContentEl) return;
    try {
      // GET /api/billing/plans answers {page,per_page,plans,total} with 6 real plans; the reader tested
      // Array.isArray() on that envelope, so the tab painted "No plans defined" for every tenant. Behind
      // it sat a SECOND defect the envelope bug was hiding: a plan's `features` is a JSONB OBJECT
      // ({"max_contacts":100,"api_access":true,…}), so `(p.features || []).slice(0, 6)` threw
      // "slice is not a function" and not one plan card could paint.
      const plans = famList(await API.get('/billing/plans'), 'plans');
      let html = '';
      if (plans.length > 0) {
        html = '<div class="plans-grid">';
        plans.forEach(p => {
          // the ONE feature shape lives in planFeatureList() beside famList(); this tab's inline copy
          // moved onto it so both shells and every plan card render identically
          const features = planFeatureList(p.features);
          // the dead "Edit Plan" button is gone with it: it had no handler at all (plan editing lives in
          // the admin-only Modules & Plans panel), so it could only ever be a lie on a real card.
          html += `<div class="plan-card">
            <div class="plan-name">${escapeHtml(p.name)}</div>
            ${planPriceHtml(p)}
            <ul class="plan-features">
              ${features.map(f => `<li class="check">✓ ${escapeHtml(f)}</li>`).join('')}
            </ul>
          </div>`;
        });
        html += '</div>';
      } else {
        html = '<div class="card"><div class="card-body"><div class="empty-state"><div class="empty-icon">💳</div><h3>No plans defined</h3><p>Create subscription plans for your platform.</p></div></div></div>';
      }
      plansContentEl.innerHTML = html;
    } catch(e) {
      plansContentEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Plans endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
