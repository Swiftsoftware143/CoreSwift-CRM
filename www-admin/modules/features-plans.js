/* CoreSwift ADMIN console module: features-plans
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── Modules & Plans: the data-driven module/feature registry ─────────────────
// Every tool is a MODULE and everything it can do is a FEATURE of it — both are ROWS in the
// database now, so there is no hardcoded module list anywhere in this file. The panel renders
// straight from GET /api/admin/modules and writes back through
// POST /api/admin/plans/:slug/modules and POST /api/admin/plans/:slug/features.
let MR_DATA = null;
const MR_CELL = 'text-align:center;padding:7px 8px;border-bottom:1px solid var(--border,#2a2a2a)';

async function loadFeatureMatrix() {
  const wrap = document.getElementById('fpWrap');
  if (!wrap) return;
  try {
    MR_DATA = await API.get('/admin/modules');
    renderModuleMatrix();
  } catch (e) {
    wrap.innerHTML = '<div style="padding:20px;color:var(--danger,#f66)">Could not load the module registry: ' +
      escapeHtml(e.message) + '</div>';
  }
}
// THE PLAN'S PAYMENT PROCESSOR (kanban t_d1a19cf8). A plan no longer carries a pasted payment page:
// migration 241 retired `plans.checkout_url` (the cosmetic path David ruled out) and gave every plan a
// REAL processor reference instead. This panel is that control:
//   * the picker offers ONLY the processors whose Test connection has PASSED on this workspace — a
//     processor nobody proved cannot be attached to a plan (the server refuses it too, so the screen
//     and the door agree);
//   * a plan left on "Platform default" inherits the workspace's active processor;
//   * the badge under the picker is the server's own readiness verdict for that plan
//     (`GET /api/billing/readiness`), i.e. whether a buyer pressing Upgrade would actually reach a
//     processor that can take the money.
let FP_PROCS = [];
function fpProcName(key) {
  if (!key) return '';
  const hit = FP_PROCS.find(p => p.provider === key);
  return (hit && hit.name) ? hit.name : key;
}
async function loadPlanPaymentLinks() {
  const wrap = document.getElementById('fpPay');
  if (!wrap) return;
  try {
    FP_PLANS = famList(await API.get('/billing/plans?include_inactive=1'), 'plans');
  } catch (e) {
    wrap.innerHTML = '<div style="padding:12px;color:var(--danger,#f66)">Could not load the plan list: ' +
      escapeHtml(e.message) + '</div>';
    return;
  }
  try {
    const p = await API.get('/payment-processors');
    FP_PROCS = (p && Array.isArray(p.items)) ? p.items : [];
  } catch (_) { FP_PROCS = []; }
  const offerable = FP_PROCS.filter(p => p.test_passed === true);
  const offerableKeys = offerable.map(p => p.provider);
  const platformDefault = (FP_PROCS.find(p => p.active) || {}).provider || '';

  const rows = FP_PLANS.map(p => {
    const current = String(p.payment_processor || '');
    const opts = ['<option value=""' + (current ? '' : ' selected') + '>Platform default' +
      (platformDefault ? ' (' + escapeHtml(fpProcName(platformDefault)) + ')' : ' — none chosen') + '</option>']
      .concat(offerable.map(o => '<option value="' + escapeHtml(o.provider) + '"' +
        (current === o.provider ? ' selected' : '') + '>' + escapeHtml(o.name) + '</option>'))
      .concat(current && offerableKeys.indexOf(current) < 0
        ? ['<option value="' + escapeHtml(current) + '" selected>' + escapeHtml(fpProcName(current)) +
           ' — test not passed</option>']
        : []);
    return '<tr>' +
      '<td><strong>' + escapeHtml(p.name || p.slug || '') + '</strong>' +
        '<div style="font-size:11px;color:var(--text-muted)">' + planPriceHtml(p, true) + '</div></td>' +
      '<td><select class="input" data-proc="' + escapeHtml(String(p.id)) + '" style="min-width:220px">' +
        opts.join('') + '</select>' +
        '<div data-procnote="' + escapeHtml(String(p.id)) + '" style="margin-top:4px;font-size:11px;color:var(--text-muted)"></div></td>' +
      '<td><button class="btn btn-primary btn-sm" data-procsave="' + escapeHtml(String(p.id)) + '">Save</button></td>' +
      '<td>' + (p.is_active === false
        ? '<span class="badge" style="background:#fef3c7;color:#92400e">not on sale</span>'
          + '<div style="font-size:11px;color:var(--text-muted);margin-top:4px">Buyers cannot see or buy this tier.</div>'
          + '<button class="btn btn-primary btn-sm" style="margin-top:6px" data-sale="' + escapeHtml(String(p.id)) + '" data-sale-on="1">Put on sale</button>'
        : '<span class="badge badge-success">on sale</span>'
          + '<button class="btn btn-sm" style="margin-top:6px" data-sale="' + escapeHtml(String(p.id)) + '" data-sale-on="0">Take off sale</button>') +
      '</td>' +
      '</tr>';
  }).join('');

  const paidPlans = FP_PLANS.filter(p => (Number(p.price_monthly || 0) > 0 || Number(p.price_yearly || 0) > 0) && p.is_active !== false);
  const provable = paidPlans.filter(p => {
    const k = String(p.payment_processor || platformDefault || '');
    return k && offerableKeys.indexOf(k) >= 0;
  });
  const noneSellable = paidPlans.length > 0 && provable.length === 0;
  const summary = '<div class="card" id="fpPaySummary" style="margin-bottom:16px;border-left:4px solid ' +
      ((paidPlans.length && provable.length === paidPlans.length) ? '#10b981' : '#ef4444') + '"><div class="card-body">' +
      '<strong style="display:block;margin-bottom:4px">' +
      (paidPlans.length === 0
        ? 'No paid plan is on sale'
        : noneSellable
          ? 'Card checkout is off: none of the ' + paidPlans.length + ' paid plans charges on a processor that passed its test (buyers can still pay by the instructions on How Customers Pay)'
          : provable.length + ' of ' + paidPlans.length + ' paid plans charge on a processor that passed its test') +
      '</strong><div style="font-size:13px;color:var(--text-muted)">' +
      (offerable.length === 0
        ? 'No processor has passed its Test connection yet. Open Integration Center &rarr; Provider keys, paste your Stripe / NMI / Electronic Payments keys and press Test connection — only proven processors can be attached to a plan.'
        : 'A plan charges on its own processor. Choose one below; a plan left on the platform default uses ' +
          (platformDefault ? escapeHtml(fpProcName(platformDefault)) : 'nothing (no active processor is chosen)') + '.') +
      '</div></div></div>';

  wrap.innerHTML = summary + '<div class="card"><div class="card-header"><h3 style="margin:0;font-size:16px">Payment processor per plan</h3></div>' +
    '<div class="card-body">' +
    '<p style="font-size:13px;color:var(--text-muted);margin:0 0 12px">Each plan takes the money on ONE processor — this is the live door: a buyer pressing Upgrade on the plan gets that processor&#39;s own hosted page, and the workspace is switched onto the plan only when that processor&#39;s signed webhook confirms the payment. Two plans may sit on two different processors at the same time. Only processors whose <strong>Test connection</strong> has passed are offered; the badge under the plan says whether the server believes a buyer could pay right now.</p>' +
    '<div class="table-wrap"><table class="table"><thead><tr><th>Plan</th><th>Processor</th><th></th><th>On sale</th></tr></thead><tbody>' +
    (rows || '<tr><td colspan="4">No plans found</td></tr>') + '</tbody></table></div></div></div>';
  wrap.querySelectorAll('[data-procsave]').forEach(b => {
    b.addEventListener('click', () => savePlanProcessor(b.getAttribute('data-procsave'), b));
  });
  wrap.querySelectorAll('[data-sale]').forEach(b => {
    b.addEventListener('click', () => setPlanSale(b.getAttribute('data-sale'), b.getAttribute('data-sale-on') === '1', b));
  });
  // The server's own per-plan verdict, painted under the picker. Read-only, and only from a SUCCESSFUL
  // read, so a failed request never turns into a claim about the till.
  try {
    const r = await API.get('/billing/readiness?fresh=1');
    const byslug = {};
    (Array.isArray(r && r.plans) ? r.plans : []).forEach(v => { byslug[String(v.slug)] = v; });
    FP_PLANS.forEach(p => {
      const slot = wrap.querySelector('[data-procnote="' + String(p.id) + '"]');
      const v = byslug[String(p.slug)];
      if (!slot || !v) return;
      const map = {
        ok: ['#16a34a', 'A buyer can pay on ' + fpProcName(v.processor)],
        no_processor: ['#dc2626', 'No processor chosen for this plan'],
        processor_untested: ['#dc2626', 'That processor has not passed its Test connection'],
        not_configured: ['#dc2626', 'That processor has no enabled key stored']
      };
      const hit = map[v.reason] || ['#92400e', 'Could not check this plan just now'];
      slot.style.color = hit[0];
      slot.textContent = hit[1];
    });
  } catch (_) { /* platform-admin only; a tenant just sees no verdict */ }
}

// PUT A TIER ON SALE (or take it off). The customer's modal lists ACTIVE plans only, so this is
// the one switch that decides whether a tier can be seen or bought at all.
async function setPlanSale(id, on, btn) {
  if (!id || !btn || btn.disabled) return;
  const plan = FP_PLANS.find(p => String(p.id) === String(id)) || {};
  const name = String(plan.name || plan.slug || 'this plan');
  if (!on && !confirm('Take "' + name + '" off sale? Buyers will stop seeing it and every plan writer will refuse it until it is put back on.')) return;
  btn.disabled = true;
  try {
    await API.patch('/billing/plans/' + encodeURIComponent(id), { is_active: !!on });
    toast(on ? name + ' is on sale — buyers can see and choose it' : name + ' is off sale — buyers cannot see or buy it', 'success');
    await loadPlanPaymentLinks();
  } catch (e) {
    btn.disabled = false;
    toast('Could not change the sale state: ' + e.message, 'error');
  }
}

async function savePlanProcessor(id, btn) {
  const sel = document.querySelector('#fpPay [data-proc="' + id + '"]');
  if (!sel || !btn || btn.disabled) return;
  btn.disabled = true;
  btn.textContent = 'Saving…';
  try {
    // `''` CLEARS the plan's processor (inherit the platform's); a name switches it. The server refuses
    // a processor whose Test connection has not passed, with a sentence naming the fix.
    await API.patch('/billing/plans/' + encodeURIComponent(id), { payment_processor: String(sel.value || '') });
    toast(sel.value ? 'Plan now charges on ' + fpProcName(sel.value) : 'Plan now uses the platform default processor', 'success');
    await loadPlanPaymentLinks();
  } catch (e) {
    btn.disabled = false;
    btn.textContent = 'Save';
    toast('Could not save the processor: ' + e.message, 'error');
  }
}

// `indeterminate` cannot be expressed in HTML markup — it is a DOM property. This runs right after the
// matrix is written and applies it, so a parent checkbox shows "some of this module is on" instead of
// claiming either full or none.
function markPartialModules() {
  document.querySelectorAll('#fpWrap input[data-partial="1"]').forEach(el => {
    el.indeterminate = true;
  });
}

function renderModuleMatrix() {
  const wrap = document.getElementById('fpWrap');
  if (!wrap || !MR_DATA) return;
  const plans = MR_DATA.plans || [], mods = MR_DATA.modules || [];
  if (!plans.length || !mods.length) {
    wrap.innerHTML = '<div style="padding:20px;color:var(--text-muted)">The registry returned no plans or no modules.</div>';
    return;
  }
  let h = '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;min-width:900px">' +
    '<thead><tr><th style="text-align:left;padding:8px;border-bottom:2px solid var(--border,#333)">Module / feature</th>';
  // A COLUMN MUST SAY WHETHER A BUYER CAN PICK IT (measured 2026-12-03): seven identical columns
  // named Inbox and Pro read as seven sellable levels, while `inbox` is a waiting-list plan and `pro`
  // is retired. `is_active` now rides in the catalogue (module_registry::catalogue), so the header
  // states it instead of leaving the operator to guess. The ticks stay editable — a waiting-list
  // plan still needs its modules chosen before it goes on sale — they just cannot be mistaken for a
  // sale.
  const notOnSale = [];
  plans.forEach(p => {
    const off = p.is_active === false;
    if (off) notOnSale.push(p.name || p.slug);
    h += '<th style="text-align:center;padding:8px;border-bottom:2px solid var(--border,#333)' + (off ? ';opacity:.72' : '') + '">' +
      escapeHtml(p.name || p.slug) +
      (off ? '<div style="font-size:10px;font-weight:600;letter-spacing:.04em;color:var(--warning,#d19a2a)">NOT ON SALE</div>' : '') +
      '</th>';
  });
  h += '</tr></thead><tbody>';
  mods.forEach(m => {
    const ma = m.assignments || {};
    h += '<tr style="background:rgba(255,255,255,0.035)">' +
      '<td style="padding:8px;border-bottom:1px solid var(--border,#2a2a2a)">' +
      '<strong>' + escapeHtml((m.icon ? m.icon + ' ' : '') + m.name) + '</strong>' +
      (m.is_active ? '' : ' <span style="font-size:11px;color:var(--text-muted)">(inactive)</span>') +
      '<br><span style="color:var(--text-muted);font-size:11px">module &middot; ' + escapeHtml(m.key) + '</span></td>';
    plans.forEach(p => {
      const on = !!(ma[p.slug] && ma[p.slug].enabled);
      // The module is a PARENT, so its checkbox must show the state of its CHILDREN, not the module's
      // own row. A plan can legitimately have some of a module's features on and some off (that is the
      // whole point of "fine-tune underneath"), and a parent ticked while half its children are off is
      // the one way this screen can lie. `indeterminate` is a PROPERTY, not an attribute, so it cannot
      // be written in the markup — it is tagged here and set by markPartialModules() after the render.
      const feats = m.features || [];
      const onCount = feats.filter(f => {
        const a = (f.assignments || {})[p.slug] || {};
        return f.kind === 'limit'
          ? (a.limit_value !== null && a.limit_value !== undefined && a.enabled !== false)
          : !!a.enabled;
      }).length;
      const partial = onCount > 0 && onCount < feats.length;
      h += '<td style="' + MR_CELL + 'background:rgba(255,255,255,0.035)">' +
        '<input type="checkbox" style="width:18px;height:18px;cursor:pointer"' + (on ? ' checked' : '') +
        (partial ? ' data-partial="1" title="' + onCount + ' of ' + feats.length + ' features enabled — tick to grant all"' : '') +
        ' onchange="saveModule(this)" data-slug="' + escapeHtml(p.slug) + '" data-key="' + escapeHtml(m.key) + '"></td>';
    });
    h += '</tr>';
    (m.features || []).forEach(f => {
      const fa = f.assignments || {};
      h += '<tr><td style="padding:6px 8px 6px 28px;border-bottom:1px solid var(--border,#222)">' +
        '<span style="color:var(--text-secondary)">' + escapeHtml(f.name) + '</span><br>' +
        '<span style="color:var(--text-muted);font-size:11px">' + escapeHtml(f.key) + ' &middot; ' +
        escapeHtml(f.kind) + (f.unit ? ' (' + escapeHtml(f.unit) + ')' : '') + '</span></td>';
      plans.forEach(p => {
        const a = fa[p.slug] || {};
        h += '<td style="' + MR_CELL + '">';
        if (f.kind === 'limit') {
          h += '<input type="number" step="any" placeholder="—" value="' +
            (a.limit_value === null || a.limit_value === undefined ? '' : escapeHtmlAttr(String(a.limit_value))) + '"' +
            ' style="width:92px;padding:4px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:4px;color:var(--text-primary)"' +
            ' onchange="saveFeature(this, true)" data-slug="' + escapeHtml(p.slug) + '" data-key="' + escapeHtml(f.key) + '">';
        } else {
          h += '<input type="checkbox" style="width:18px;height:18px;cursor:pointer"' + (a.enabled ? ' checked' : '') +
            ' onchange="saveFeature(this, false)" data-slug="' + escapeHtml(p.slug) + '" data-key="' + escapeHtml(f.key) + '">';
        }
        h += '</td>';
      });
      h += '</tr>';
    });
  });
  h += '</tbody></table></div>' +
    '<p style="color:var(--text-secondary);margin-top:12px;max-width:900px">Tick a <strong>module</strong> to grant the whole tool to a plan, ' +
    'then fine-tune its individual <strong>features</strong> underneath. A feature of kind <em>limit</em> takes a number (leave it empty to switch the limit off). ' +
    'Changes save immediately and are enforced on the next request; a key no plan has been assigned denies by default.' +
    (notOnSale.length ? ' <strong>A column marked NOT ON SALE</strong> (' + escapeHtml(notOnSale.join(', ')) +
      ') is not a level a buyer can pick right now; its ticks are kept so the plan is ready the day it goes on sale, and they sell nothing until then.' : '') +
    '</p>' +
    tenantOverrideCard();
  wrap.innerHTML = h;
  markPartialModules();
  // The card's pickers (accounts + plans) are populated AFTER the card is in the document — the
  // same ordering rule this panel already follows (its own loader lives in TAB_LOADERS).
  loadTenantPlanPickers();
}

// Per-tenant plan + overrides. The account/plan pickers are the OPERATOR's plan-assignment
// instrument (PUT /api/admin/tenants/:id/plan, kanban t_f1ffb865). Before it existed there was NO
// surface anywhere that could put an account other than the operator's own workspace on a plan —
// both /api/billing/subscription writers take the tenant from the caller's own claim — so every
// account sat on its signup plan until someone ran hand-written SQL. The account is chosen from
// the real tenant list, because an id typed by hand is not "one action".
function tenantOverrideCard() {
  return '<div class="card" style="margin-top:22px"><div class="card-header">Per-tenant plan &amp; overrides</div>' +
    '<div class="card-body"><p style="color:var(--text-secondary);margin-bottom:10px">' +
    'Assign the account&rsquo;s plan and billing cycle here, then fine-tune a single module or feature below — ' +
    'an override beats the plan for that one account.</p>' +
    '<div class="form-group"><label for="toTenant">Account</label>' +
    '<select id="toTenant" data-ops="to-tenant" onchange="loadTenantEntitlements()"><option value="">Loading accounts…</option></select></div>' +
    '<div class="form-group"><label for="toPlan">Plan</label>' +
    '<select id="toPlan" data-ops="to-plan"><option value="">Loading plans…</option></select></div>' +
    '<div class="form-group"><label for="toCycle">Billing cycle</label>' +
    '<select id="toCycle" data-ops="to-cycle"><option value="monthly">Monthly</option><option value="yearly">Yearly</option></select></div>' +
    '<button class="btn btn-primary btn-sm" data-ops="to-assign" onclick="assignPlanToTenant()">Assign plan</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="loadTenantEntitlements()">Load entitlements</button>' +
    '<div id="toAssignStatus" style="margin-top:8px;color:var(--text-secondary)"></div>' +
    '<div id="toResult" style="margin-top:12px"></div></div></div>';
}
async function loadTenantPlanPickers() {
  const tSel = document.getElementById('toTenant');
  if (!tSel) return;
  try {
    if (!TP_TENANTS.length) {
      const td = await API.get('/admin/tenants');
      TP_TENANTS = (td && td.tenants) || [];
    }
    tSel.innerHTML = TP_TENANTS.length
      ? '<option value="">— select account —</option>' + TP_TENANTS.map(t =>
          '<option value="' + escapeHtmlAttr(t.id) + '">' +
          escapeHtml(t.name || t.slug || t.id) + '</option>').join('')
      : '<option value="">(no accounts returned)</option>';
  } catch (e) {
    tSel.innerHTML = '<option value="">(accounts: ' + escapeHtml(e.message) + ')</option>';
  }
  const pSel = document.getElementById('toPlan');
  if (!pSel) return;
  try {
    if (!TP_PLANS.length) TP_PLANS = famList(await API.get('/billing/plans'), 'plans');
    pSel.innerHTML = TP_PLANS.length
      ? '<option value="">— select plan —</option>' + TP_PLANS.map(p =>
          '<option value="' + escapeHtmlAttr(p.slug) + '">' + escapeHtml(p.name) +
          ' (' + escapeHtml(p.slug) + ')</option>').join('')
      : '<option value="">(no plans returned)</option>';
  } catch (e) {
    pSel.innerHTML = '<option value="">(plans: ' + escapeHtml(e.message) + ')</option>';
  }
}

// One action: pick the account, pick the plan (and cycle), press Assign. The answer that matters
// is the one the server sent back — the status line prints the plan and cycle it actually wrote
// and whether it created the row or updated it, and the entitlements below are re-read.
async function assignPlanToTenant() {
  const tSel = document.getElementById('toTenant'), pSel = document.getElementById('toPlan'),
    cSel = document.getElementById('toCycle'), st = document.getElementById('toAssignStatus');
  if (!tSel || !pSel) return;
  const tenant = (tSel.value || '').trim();
  const slug = (pSel.value || '').trim();
  const cycle = (cSel && cSel.value) || 'monthly';
  if (!tenant) { if (st) st.textContent = 'Pick an account first.'; return; }
  if (!slug) { if (st) st.textContent = 'Pick a plan first.'; return; }
  const acct = (tSel.options[tSel.selectedIndex] || {}).text || tenant;
  if (!window.confirm('Move "' + acct + '" to the "' + slug + '" plan (' + cycle + ')?')) return;
  if (st) st.textContent = 'Assigning…';
  try {
    const r = await API.put('/admin/tenants/' + encodeURIComponent(tenant) + '/plan',
      { plan_slug: slug, billing_cycle: cycle });
    const p = (r && r.plan) || {};
    const name = p.name || p.slug || slug;
    if (st) st.textContent = 'Applied: ' + name + ' · ' + ((r && r.billing_cycle) || cycle) +
      (r && r.created_row ? ' · plan row created' : ' · existing row updated') +
      // DID THE CUSTOMER LEARN? The server writes an in-console notice and (when the address is a
      // real one) an email, and reports which happened. Printing it here is the difference between
      // an operator knowing the buyer was told and assuming it.
      (r && r.notification_id ? ' · notice in their console' : '') +
      (r && r.notified_email === true
        ? ' · customer emailed'
        : ' · no email' + ((r && r.notified_reason) ? ' (' + r.notified_reason + ')' : ''));
    toast('Account moved to ' + name, 'success');
    // The workspace list's PLAN column caches each account's label; drop the one this call moved so
    // the list cannot keep showing the tier the account just left. Its plain-text twin (the plan-mix
    // counts) is dropped in the same breath, and any active plan chip is released, because the row
    // this call moved may no longer belong to the group being shown.
    try { delete TENANT_PLANS[tenant]; } catch (_) { }
    try { delete TENANT_PLAN_LABELS[tenant]; } catch (_) { }
    TENANT_PLAN_FILTER = null;
    loadTenantEntitlements();
  } catch (e) {
    if (st) st.textContent = 'Failed: ' + e.message;
    toast('Assign failed: ' + e.message, 'error');
  }
}

async function loadTenantEntitlements() {
  const el = document.getElementById('toTenant'), out = document.getElementById('toResult');
  if (!el || !out) return;
  const id = (el.value || '').trim();
  if (!id) { out.innerHTML = '<p style="color:var(--warning,#fa0)">Pick an account first.</p>'; return; }
  out.innerHTML = '<div style="color:var(--text-muted)">Loading…</div>';
  try {
    const d = await API.get('/admin/tenants/' + encodeURIComponent(id) + '/entitlements');
    const ents = d.entitlements || [];
    // The gate's own absence rule, said out loud: no active tenant_plans row means every registered
    // module is GRANTED (`source: no_plan`), so a bare "none assigned" would read as "unconfigured"
    // when the truth is "unlimited" (kanban t_e6141896). Rendered in the warning colour.
    const noPlan = d.no_plan === true;
    const planLabel = (d.plan && (d.plan.name || d.plan.slug)) ||
      (noPlan ? 'no plan row — all modules allowed' : 'none assigned');
    let t = '<div style="color:var(--text-secondary);margin-bottom:8px">Plan: <strong' +
      (noPlan ? ' style="color:var(--warning,#fa0)"' : '') + '>' +
      escapeHtml(planLabel) + '</strong>' +
      (d.plan ? ' &middot; ' + escapeHtml(d.plan.billing_cycle || '—') +
        ' &middot; ' + escapeHtml(d.plan.status || '—') : '') +
      (noPlan ? ' &middot; no plan row: every registered module is granted (nothing is denied) until a plan is assigned' : '') +
      ' &middot; denied: ' +
      escapeHtml((d.denied || []).join(', ') || 'none') + '</div>' +
      '<div style="overflow:auto;max-height:420px"><table style="width:100%;border-collapse:collapse">' +
      '<thead><tr><th style="text-align:left;padding:6px 10px;border-bottom:1px solid var(--border,#333)">Key</th>' +
      '<th style="text-align:left;padding:6px 10px;border-bottom:1px solid var(--border,#333)">Effective</th>' +
      '<th style="text-align:left;padding:6px 10px;border-bottom:1px solid var(--border,#333)">Limit</th>' +
      '<th style="text-align:left;padding:6px 10px;border-bottom:1px solid var(--border,#333)">Why</th>' +
      '<th style="text-align:left;padding:6px 10px;border-bottom:1px solid var(--border,#333)">Override</th></tr></thead><tbody>';
    ents.forEach(e => {
      t += '<tr><td style="padding:6px 10px">' + escapeHtml(e.key) + '</td>' +
        '<td style="padding:6px 10px">' + (e.enabled
          ? '<span style="color:var(--success,#4c4)">granted</span>'
          : '<span style="color:var(--danger,#f66)">denied</span>') + '</td>' +
        '<td style="padding:6px 10px;color:var(--text-muted)">' +
          escapeHtml(e.limit_value === null || e.limit_value === undefined ? '—' : String(e.limit_value)) + '</td>' +
        '<td style="padding:6px 10px;color:var(--text-muted)">' + escapeHtml(e.source) + '</td>' +
        '<td style="padding:6px 10px"><input type="checkbox" style="width:16px;height:16px;cursor:pointer"' +
          (e.enabled ? ' checked' : '') + ' onchange="saveOverride(this)" data-tenant="' + escapeHtml(id) +
          '" data-key="' + escapeHtml(e.key) + '">' +
          (e.source === 'tenant_override' ? ' <span style="font-size:11px;color:var(--accent,#6af)">override</span>' : '') +
        '</td></tr>';
    });
    out.innerHTML = t + '</tbody></table></div>';
  } catch (e) {
    out.innerHTML = '<p style="color:var(--danger,#f66)">Could not load entitlements: ' + escapeHtml(e.message) + '</p>';
  }
}

async function saveModule(el) {
  const slug = el.dataset.slug, key = el.dataset.key, on = el.checked;
  el.disabled = true;
  try {
    await API.post('/admin/plans/' + encodeURIComponent(slug) + '/modules', { module_key: key, enabled: on });
    if (MR_DATA) {
      const m = (MR_DATA.modules || []).find(x => x.key === key);
      if (m) { m.assignments = m.assignments || {}; m.assignments[slug] = { enabled: on }; }
    }
    toast(key + ' module turned ' + (on ? 'ON' : 'OFF') + ' for ' + slug, 'success');
  } catch (e) {
    el.checked = !on;
    toast('Save failed: ' + e.message, 'error');
  } finally {
    el.disabled = false;
  }
}

async function saveFeature(el, isLimit) {
  const slug = el.dataset.slug, key = el.dataset.key;
  let body;
  if (isLimit) {
    const raw = (el.value || '').trim();
    body = { feature_key: key, enabled: raw !== '', limit_value: raw === '' ? null : Number(raw) };
  } else {
    body = { feature_key: key, enabled: el.checked };
  }
  el.disabled = true;
  try {
    await API.post('/admin/plans/' + encodeURIComponent(slug) + '/features', body);
    toast(key + ' saved for ' + slug, 'success');
  } catch (e) {
    toast('Save failed: ' + e.message, 'error');
  } finally {
    el.disabled = false;
  }
}

async function saveOverride(el) {
  const tenant = el.dataset.tenant, key = el.dataset.key, on = el.checked;
  el.disabled = true;
  try {
    await API.post('/admin/tenants/' + encodeURIComponent(tenant) + '/overrides', { feature_key: key, enabled: on });
    toast(key + ' override set to ' + (on ? 'granted' : 'denied'), 'success');
    loadTenantEntitlements();
  } catch (e) {
    el.checked = !on;
    toast('Override failed: ' + e.message, 'error');
  } finally {
    el.disabled = false;
  }
}
TAB_RENDERERS['features-plans'] = () => {
    // the load itself lives in TAB_LOADERS['features-plans'] — see the note there
    return pageHeader('Modules & Plans', 'Every module and every feature, assigned per plan — read from the registry, enforced on every request') +
      '<div id="fpWrap"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the module registry…</div></div>' +
      '<div id="fpPay" style="margin-top:24px"></div>';
  };

TAB_LOADERS['features-plans'] = async () => { await loadFeatureMatrix(); await loadPlanPaymentLinks(); };
