/* CoreSwift ADMIN console module: tenants
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
   // id -> name, filled from the list the operator clicked in
// id -> the owner's address, filled from the SAME row. The "Resend sign-in" control needs the
// address of the workspace it was pressed on, and reading it from here keeps the row's markup free
// of an inline address (an apostrophe or a `+alive@…` variant would otherwise break the attribute).
let TENANT_EMAILS = {};

// The banner outlives #appWrap because it lives on <body>. One place tears it down, so no path can
// leave a red "viewing as" bar over the sign-in card.
function impRemoveBanner() {
  var b = document.getElementById('imp-banner');
  if (b && b.parentNode) b.parentNode.removeChild(b);
}
function showImpersonationBanner(name) {
  let b = document.getElementById('imp-banner');
  if (!b) { b = document.createElement('div'); b.id = 'imp-banner'; document.body.appendChild(b); }
  b.setAttribute('style', 'position:fixed;top:0;left:0;right:0;z-index:99999;background:#e11d48;' +
    'color:#fff;padding:8px 24px;font-size:13px;font-weight:600;display:flex;justify-content:center;' +
    'align-items:center;gap:12px;box-shadow:0 2px 8px rgba(0,0,0,.25)');
  b.innerHTML = '<span>\u26A0\uFE0F Viewing as <strong id="imp-name"></strong> — every screen below ' +
    'belongs to that account, not to yours</span>' +
    '<button id="imp-stop" style="background:#fff;color:#e11d48;border:none;border-radius:4px;' +
    'padding:4px 12px;font-size:12px;font-weight:600;cursor:pointer">Stop impersonating</button>';
  document.getElementById('imp-name').textContent = name || 'this workspace';
  document.getElementById('imp-stop').onclick = stopImpersonation;
}

async function stopImpersonation() {
  // Tell the server first, so the session it minted is actually ended and not merely dropped by the
  // browser. A failure here must not strand the operator in the tenant either.
  try { await API.call('POST', '/admin/stop-impersonation'); } catch (e) { /* fall through */ }
  const orig = localStorage.getItem(IMP_ORIG_KEY);
  localStorage.removeItem(IMP_ORIG_KEY);
  localStorage.removeItem(IMP_NAME_KEY);
  localStorage.removeItem(IMP_ID_KEY);
  if (orig) { STATE.token = orig; localStorage.setItem('crm_token', orig); }
  window.location.reload();
}

window.crmImpersonate = async function (tenantId) {
  if (!tenantId) return;
  const name = TENANT_NAMES[tenantId] || '';
  try {
    const res = await API.call('POST', '/admin/impersonate', { tenant_id: tenantId });
    const token = res && (res.impersonation_token || res.token || res.access_token);
    if (!token) { toast('No impersonation token was returned', 'error'); return; }
    // Keep the operator's OWN session before it is replaced, so Stop puts them back exactly here.
    if (!localStorage.getItem(IMP_ORIG_KEY)) localStorage.setItem(IMP_ORIG_KEY, STATE.token);
    localStorage.setItem(IMP_NAME_KEY, name);
    localStorage.setItem(IMP_ID_KEY, tenantId);
    STATE.token = token;
    localStorage.setItem('crm_token', token);
    showImpersonationBanner(name);
    toast('Viewing ' + (name || 'the workspace') + ' — a 15 minute session', 'info');
    // Re-render from the top, so every panel refetches under the tenant's token rather than
    // leaving the operator's own numbers on screen under a banner that says otherwise.
    STATE.activeTab = 'dashboard';
    showApp();
  } catch (e) {
    toast((e && e.message) || 'Could not open that account', 'error');
  }
};
// A PROBE WORKSPACE CAN ARRIVE WITH NO OWNER USER AT ALL (2026-11-09). A harness that mints a
// tenant and no member leaves `owner_email` empty, so the owner predicate above reads "" and the row
// is listed as an ordinary customer with "no user" — invisible to both the badge and the filter.
// Measured live on this console: three such rows ("Probe Customer's Workspace" x2, "Probe Cx's
// Workspace") sat in the operator's workspace list while the sweep tool saw them as residue. The
// tenant's own NAME and SLUG carry the tell, so they join the predicate. The slug shapes are the
// sweep tool's own (`probe-`, `zz-`, `b124probe`, `md-`).
const PROBE_SLUG_RE = /^(?:probe-|zz-|b124probe|md-)/i;
const PROBE_NAME_RE = /^probe\b/i;
function isProbeTenant(t) {
  if (!t) return false;
  if (isProbeOwner(String(t.owner_email || t.email || ''))) return true;
  if (PROBE_SLUG_RE.test(String(t.slug || t.tenant_slug || ''))) return true;
  return PROBE_NAME_RE.test(String(t.name || ''));
}
const tenantOwnerCell = (t) => {
  const oe = String((t && (t.owner_email || t.email)) || '').trim();
  const badge = isProbeTenant(t)
    ? ' <span class="badge badge-warning" title="a reserved address, a probe-shaped slug, or a probe-named workspace — a harness artifact, not a customer">probe</span>'
    : '';
  if (!oe) return '<span style="color:var(--text-muted)">no user</span>' + badge + machineMintBadge(t);
  return escapeHtml(oe) + badge;
};
// A MACHINE-MINTED WORKSPACE HAS A UUID FOR A SLUG AND NOBODY TO SIGN IN (measured 2026-12-07: two
// rows named "FS-LegB" with slug c20605e4-…/eadf0874-…, one contact each, zero users). A real
// workspace's slug is derived from its own name, so a bare uuid can only come from a minting door —
// an app provisioned a workspace for a lead and the person never claimed it. It is NOT a probe (the
// probe badge and the Select-probes control deliberately ignore no-owner rows so a portfolio/copy row
// can never be swept), and it is NOT a customer either. Before this badge the row read as an ordinary
// workspace whose owner cell merely said "no user", which is how such rows accumulate unseen in the
// operator's list until he asks "who is this?".
const UUID_SLUG_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
function machineMintBadge(t) {
  if (!t) return '';
  const oe = String((t.owner_email || t.email) || '').trim();
  if (oe) return '';
  const slug = String(t.slug || t.tenant_slug || '').trim();
  if (!UUID_SLUG_RE.test(slug)) return '';
  return ' <span class="badge badge-muted" data-ops="tenant-machine-mint" title="Minted by an app\'s provisioning door for a lead that never claimed it: the slug is a bare uuid and no user row exists. Not a customer and not a probe — read it before deleting.">unclaimed</span>';
}
// The PLAN cell of the workspace list. `GET /api/admin/tenants` resolves each row's tier in ONE read
// (2026-12-04), so the cell is painted HERE, from the row itself, and cached under the same keys the
// progressive filler below uses — the table is complete on first paint and the screen makes no
// per-account requests. A row from an older server (no `plan` / `no_plan` key at all) keeps the old
// `…` placeholder and the one-read-per-row filler, so the two shapes cannot disagree.
function tenantPlanCell(t) {
  const id = String((t && t.id) || '');
  if (!t || (t.plan === undefined && t.no_plan === undefined)) {
    return '<span data-plan-for="' + escapeHtmlAttr(id) + '" style="color:var(--text-muted)">…</span>';
  }
  let html, label;
  if (t.plan && (t.plan.name || t.plan.slug)) {
    const name = String(t.plan.name || t.plan.slug);
    const status = t.plan.status ? String(t.plan.status) : '';
    html = escapeHtml(name) + (status && status !== 'active'
      ? ' <span class="badge badge-muted">' + escapeHtml(status) + '</span>' : '');
    label = name;
  } else if (t.no_plan === true) {
    html = '<span style="color:var(--warning,#fa0)" title="No plan row: every registered module is granted until a plan is assigned">no plan row</span>';
    label = 'no plan row';
  } else {
    html = '<span style="color:var(--text-muted)">none assigned</span>';
    label = '\u2014';
  }
  if (id) { TENANT_PLANS[id] = html; TENANT_PLAN_LABELS[id] = label; }
  return '<span data-plan-for="' + escapeHtmlAttr(id) + '">' + html + '</span>';
}

// Per-tenant PLAN label cache for the workspace list (`id -> html`), so switching tabs does not
// re-read every account. Only `assignPlanToTenant` changes a plan, and it clears the entry it moved.
let TENANT_PLANS = {};
// The plain-text twin of the cache above (`id -> "Free" | "no plan row" | "—"`), used only to count
// the plan mix; and the chip currently pressed (null = every workspace). Both live beside the cache
// so a re-read and a filter can never drift apart.
let TENANT_PLAN_LABELS = {};
let TENANT_PLAN_FILTER = null;

// The CSV the operator downloads from the workspace list (2026-11-19). It is built from the TABLE
// as drawn — same rows, same probe filter, same plan chips, same column values — so the file and
// the screen can never disagree, and no extra request is made. Columns: Name, Slug, Owner, Status,
// Plan, Created. The owner cell's `probe` badge is stripped, since the badge is a console hint and
// not part of the address.
function tenantsCsvCell(v) {
  const s = String(v == null ? '' : v).replace(/\s+/g, ' ').trim();
  return /[",\n]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s;
}
function tenantsCsvText() {
  const table = document.querySelector('#tenantsTable table');
  if (!table) return '';
  const lines = ['Name,Slug,Owner,Status,Plan,Created'];
  Array.from(table.querySelectorAll('tbody tr')).forEach(tr => {
    if (tr.style.display === 'none') return;           // hidden by the probe filter or a plan chip
    const cells = Array.from(tr.querySelectorAll('td'));
    if (!cells.length) return;
    const owner = String(cells[3] ? cells[3].textContent : '').replace(/\s*\bprobe\s*$/i, '').trim();
    const vals = [
      cells[1] ? cells[1].textContent : '',
      cells[2] ? cells[2].textContent : '',
      owner,
      cells[4] ? cells[4].textContent : '',
      cells[5] ? cells[5].textContent : '',
      cells[6] ? cells[6].textContent : '',
    ];
    lines.push(vals.map(tenantsCsvCell).join(','));
  });
  return lines.join('\r\n');
}
function downloadTenantsCsv() {
  const text = tenantsCsvText();
  const lines = text ? text.split('\r\n').length - 1 : 0;
  if (!lines) { toast('There is no workspace row to export in this view.', 'error'); return; }
  const stamp = new Date().toISOString().slice(0, 10);
  const blob = new Blob(['\ufeff' + text], { type: 'text/csv;charset=utf-8' });
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = 'coreswift-workspaces-' + stamp + '.csv';
  document.body.appendChild(a);
  a.click();
  setTimeout(() => { URL.revokeObjectURL(a.href); a.remove(); }, 1000);
  toast('Exported ' + lines + ' workspace' + (lines === 1 ? '' : 's') + ' to a CSV file.', 'success');
}

async function createWorkspaceFromForm() {
  const out = document.getElementById('nwResult');
  const name = (document.getElementById('nwName') || {}).value || '';
  const email = (document.getElementById('nwEmail') || {}).value || '';
  if (out) { out.textContent = 'Creating the workspace…'; out.style.color = ''; }
  try {
    const r = await mintWorkspace(name, email);
    if (out) out.textContent = workspaceMintSentence(r);
    await loadTenantsTab();
  } catch (e) {
    if (out) { out.textContent = planGateText(e); out.style.color = 'var(--danger, #b91c1c)'; }
  }
}

// RESEND SIGN-IN (2026-12-02) — the control the mint's failure sentence has always pointed at.
// Until now the console could CREATE a workspace but never send its sign-in again: the sentence said
// "resend the credentials from the workspace" and no such control existed in either console. This
// calls the SAME public door the sign-in page's "Forgot your password?" uses
// (POST /api/auth/forgot-password) with the row's owner address, so the customer receives the app's
// own reset mail and no new mail path exists. The server's own answer is repeated verbatim — a
// paused mailer answers `delivery: "paused"` with a sentence, and the operator must not be told a
// link went out when it did not.
async function resendWorkspaceSignIn(btn) {
  const id = btn ? String(btn.getAttribute('data-tenant') || '') : '';
  const email = TENANT_EMAILS[id] || '';
  const name = TENANT_NAMES[id] || 'this workspace';
  if (!email) { toast('That workspace has no owner address to send to.', 'error'); return; }
  if (!window.confirm('Send a fresh sign-in email to ' + email + ' (' + name + ')?')) return;
  const label = btn ? btn.textContent : '';
  if (btn) { btn.disabled = true; btn.textContent = 'Sending…'; }
  try {
    const d = await API.post('/auth/forgot-password', { email: email });
    const msg = (d && (d.message || d.detail)) || ('A sign-in email was sent to ' + email + '.');
    toast(msg, (d && d.delivery === 'paused') ? 'warning' : 'success');
  } catch (e) {
    toast('Could not send the sign-in email: ' + planGateText(e), 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = label || 'Resend sign-in'; }
  }
}

async function loadTenantsTab() {
  const el = document.getElementById('tenantsTable');
  if (!el) return;
  const btn = document.getElementById('tnDel');

  let items = [];
  let portfolioHidden = 0;
  try {
    const data = await API.get('/admin/tenants');
    items = Array.isArray(data) ? data : ((data && (data.tenants || data.items)) || []);
    // ── PORTFOLIO IS NOT A CUSTOMER LIST (David, 2026-11-20) ─────────────────────────────────
    // This screen is the CUSTOMER list, so the owner's own companies must not sit in it. Until
    // 2026-11-21 the filter below was a hardcoded NAME regex (zaarhub|swiftimpact|giraudy|
    // swiftsoftware), so every portfolio company outside those four names was drawn as a customer:
    // measured live, BV Premiere Products and Xride Drivers both carry `tenants.is_portfolio = true`
    // and both appeared here. The authoritative link is GET /admin/portfolio-companies -> each row's
    // `account_tenant_id` (the same read the Portfolio Companies screen makes), so the list and that
    // screen can never disagree, and a company added tomorrow is hidden the day it is added.
    const pfSet = new Set();
    try {
      const pf = await API.get('/admin/portfolio-companies');
      ((pf && pf.portfolio_companies) || []).forEach(c => {
        if (c && c.account_tenant_id) pfSet.add(String(c.account_tenant_id));
      });
    } catch (_) { /* best-effort filter: the tenant list still draws if this read fails */ }
    // `^swiftsoftware$` is the operator's OWN platform workspace — also not a customer. When the
    // portfolio read fails, fall back to the old name guard rather than drawing everything.
    const legacyName = /zaarhub|swiftimpact|giraudy|swiftsoftware/i;
    items = items.filter(t => {
      const id = String((t && t.id) || '');
      const nm = String((t && (t.name || t.company_name || t.tenant_name)) || '').trim();
      if (pfSet.size) {
        const hide = pfSet.has(id) || /^swiftsoftware$/i.test(nm);
        if (hide && !/^swiftsoftware$/i.test(nm)) portfolioHidden++;
        return !hide;
      }
      const hide = legacyName.test(nm);
      if (hide) portfolioHidden++;
      return !hide;
    });
  } catch (e) {
    el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Tenants endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    return;
  }

  // The impersonation control needs the workspace NAME after the click; keep it keyed by id rather
  // than pasting a name into an inline onclick (a name with an apostrophe would break the attribute).
  TENANT_NAMES = {};
  TENANT_EMAILS = {};
  items.forEach(t => {
    if (!t || !t.id) return;
    TENANT_NAMES[String(t.id)] = String(t.name || '');
    TENANT_EMAILS[String(t.id)] = String(t.owner_email || t.email || '');
  });
  // Probe/test workspaces are NOT customers. They are hidden by default so the operator's list is
  // the customer list; the predicate is the same isProbeOwner() that badges the owner cell `probe`,
  // so the filter and the badge can never disagree. "Select probes" turns the filter on instead of
  // ticking rows that are not in the DOM.
  const probeSet = new Set(items
    .filter(t => isProbeTenant(t))
    .map(t => String((t && t.id) || '')));
  const showProbesEl = document.getElementById('tnShowProbes');
  if (showProbesEl) showProbesEl.onchange = () => loadTenantsTab();
  const visible = (showProbesEl && showProbesEl.checked)
    ? items
    : items.filter(t => !probeSet.has(String((t && t.id) || '')));
  // SAY WHAT IS HIDDEN (2026-11-09). The filter itself is right — a probe is not a customer — but a
  // SILENT filter means an operator reading "N workspaces" cannot see that a harness left rows
  // behind. Count the difference between the listing and the drawn rows (the same two arrays, so the
  // number can never drift from what the table shows).
  const hiddenEl = document.getElementById('tnProbeHidden');
  if (hiddenEl) {
    const n = probeSet.size;
    hiddenEl.textContent = n ? (n + ' test workspace' + (n === 1 ? '' : 's') + ' hidden') : '';
    hiddenEl.style.display = n ? 'inline-block' : 'none';
  }
  // SAY WHAT THE PORTFOLIO FILTER HID (2026-11-21). Same rule as the probe badge above: a silent
  // filter leaves the operator unable to tell a small customer list from a broken read, and leaves
  // a portfolio company's account looking lost. The count is the rows this loader actually removed,
  // so it can never drift from the table.
  const pfBadge = document.getElementById('tnPortfolioHidden');
  if (pfBadge) {
    pfBadge.textContent = portfolioHidden
      ? (portfolioHidden + ' portfolio ' + (portfolioHidden === 1 ? 'company' : 'companies') + ' hidden — open Portfolio Companies')
      : '';
    pfBadge.style.display = portfolioHidden ? 'inline-block' : 'none';
  }
  const rows = visible.map(t => [
    `<input type="checkbox" class="tn-chk" value="${escapeHtmlAttr(t.id || '')}">`,
    escapeHtml(t.name || '—'),
    `<code>${escapeHtml(t.slug || '—')}</code>`,
    tenantOwnerCell(t),
    // `is_active` is NULLABLE server-side and travels as JSON null — "unknown" is reported as
    // unknown rather than dressed up as active (the same honesty `list_all_tenants` applies).
    t.is_active === false ? '<span class="badge badge-muted">inactive</span>'
      : t.is_active === true ? '<span class="badge badge-success">active</span>'
      : '<span class="badge badge-muted">unknown</span>',
    // PLAN level — painted from the row when the list read carries it (2026-12-04), so the tier is
    // visible on first paint; a row from an older server falls back to the filler below, which reads
    // the SAME per-tenant door the card uses. Never a guess — an unknown stays '—'.
    tenantPlanCell(t),
    escapeHtml(t.created_at ? new Date(t.created_at).toLocaleDateString() : '—'),
    // Enter the workspace as its own session (15 minutes). Platform operators only — the server
    // refuses anyone else, so offering the button to a tenant would only produce a dead-end error.
    // RESEND SIGN-IN (2026-12-02): the workspace list could create a customer (the New workspace
    // form above) but had no way to send them the sign-in again — the mint's own failure sentence
    // told the operator to do it "from the workspace", a control that did not exist anywhere. The
    // action calls the SAME public door the sign-in page's "Forgot your password?" uses, so it
    // sends the app's own reset mail and adds no new mail path; the address comes from the row.
    isPlatformUser()
      ? `<button class="btn btn-sm btn-outline" onclick="crmImpersonate('${escapeHtmlAttr(t.id || '')}')">Impersonate</button>` +
        (String(t.owner_email || t.email || '').trim()
          ? ' <button class="btn btn-sm btn-outline" data-ops="tenant-resend-signin" data-tenant="' + escapeHtmlAttr(t.id || '') + '" title="Send this workspace&#39;s owner a fresh sign-in email" onclick="resendWorkspaceSignIn(this)">Resend sign-in</button>'
          : '')
      : '—',
  ]);

  el.innerHTML = dataTable(
    ['<input type="checkbox" id="tnAll" title="Select all">', 'Name', 'Slug', 'Owner', 'Status', 'Plan', 'Created', 'Actions'],
    rows, 'No workspaces returned.');

  // Wire the export AFTER the rows exist (it reads them from the table, so it must point at the
  // freshly drawn one, not a previous render).
  const csvBtnNow = document.getElementById('tnCsv');
  if (csvBtnNow) csvBtnNow.onclick = downloadTenantsCsv;

  // Fill the PLAN column progressively: one read per row, sequential so a long list cannot burst the
  // API, and the table is already usable while it fills. Values come from the gate's own answer
  // (`plan` = the active/trialing `tenant_plans` row, `no_plan` = the every-module-granted arm), so a
  // workspace with no plan row is NAMED as such instead of borrowing the free tier's name.
  (function fillTenantPlans() {
    const cells = Array.from(el.querySelectorAll('[data-plan-for]'));
    if (!cells.length) return;
    const paint = (cell, html) => { if (cell) cell.innerHTML = html; };
    const groups = {};   // plain label -> count
    const byId = {};     // account id -> plain label
    const UNKNOWN = '\u2014';
    const labelOf = (d) => {
      if (d && d.plan) return String(d.plan.name || d.plan.slug || 'plan');
      if (d && d.no_plan === true) return 'no plan row';
      return UNKNOWN;
    };
    const applyFilter = () => {
      cells.forEach(cell => {
        const tr = cell.closest('tr');
        if (!tr) return;
        const label = byId[cell.getAttribute('data-plan-for') || ''] || UNKNOWN;
        tr.style.display = (!TENANT_PLAN_FILTER || label === TENANT_PLAN_FILTER) ? '' : 'none';
      });
      paintMix();
    };
    const paintMix = () => {
      const box = document.getElementById('tnPlanMix');
      if (!box) return;
      const labels = Object.keys(groups).sort((a, b) => (groups[b] - groups[a]) || a.localeCompare(b));
      const chip = (key, text, n) =>
        '<button type="button" class="btn btn-sm ' + (TENANT_PLAN_FILTER === key ? 'btn-primary' : 'btn-outline') +
        '" data-plan-filter="' + escapeHtmlAttr(key === null ? '' : key) + '" title="Show only these workspaces">' +
        escapeHtml(text) + ' <b>' + n + '</b></button>';
      box.innerHTML = '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        chip(null, 'All workspaces', cells.length) +
        labels.map(l => chip(l, l, groups[l])).join('') +
        '<span style="color:var(--text-muted);font-size:12px">Press a plan to show only those workspaces</span></div>';
      box.querySelectorAll('[data-plan-filter]').forEach(b => {
        b.onclick = () => {
          const k = b.getAttribute('data-plan-filter') || '';
          TENANT_PLAN_FILTER = k === '' ? null : k;
          applyFilter();
        };
      });
    };
    let done = 0;
    const record = (id, label) => { byId[id] = label; groups[label] = (groups[label] || 0) + 1; };
    const finish = () => { done += 1; if (done === cells.length) applyFilter(); };
    const step = (i) => {
      if (i >= cells.length) return;
      const cell = cells[i], id = cell.getAttribute('data-plan-for') || '';
      if (TENANT_PLANS[id]) {
        paint(cell, TENANT_PLANS[id]);
        record(id, TENANT_PLAN_LABELS[id] || UNKNOWN);
        finish();
        step(i + 1);
        return;
      }
      API.get('/admin/tenants/' + encodeURIComponent(id) + '/entitlements').then(d => {
        let html;
        const label = labelOf(d);
        if (d && d.plan) {
          const name = d.plan.name || d.plan.slug || 'plan';
          const status = d.plan.status ? String(d.plan.status) : '';
          html = escapeHtml(name) + (status && status !== 'active'
            ? ' <span class="badge badge-muted">' + escapeHtml(status) + '</span>' : '');
        } else if (d && d.no_plan === true) {
          html = '<span style="color:var(--warning,#fa0)" title="No plan row: every registered module is granted until a plan is assigned">no plan row</span>';
        } else {
          html = '<span style="color:var(--text-muted)">none assigned</span>';
        }
        TENANT_PLANS[id] = html;
        TENANT_PLAN_LABELS[id] = label;
        paint(cell, html);
        record(id, label);
      }).catch(() => {
        // A failed read is reported as unknown, never as a tier the account may not be on.
        paint(cell, '<span style="color:var(--text-muted)" title="The plan could not be read">\u2014</span>');
        record(id, UNKNOWN);
      }).then(() => { finish(); step(i + 1); });
    };
    step(0);
  })();

  const boxes = () => Array.from(document.querySelectorAll('.tn-chk'));
  const all = document.getElementById('tnAll');
  const sync = () => {
    const picked = boxes().filter(b => b.checked);
    if (btn) {
      btn.disabled = picked.length === 0;
      btn.textContent = picked.length ? `Delete selected (${picked.length})` : 'Delete selected';
    }
    if (all) all.checked = boxes().length > 0 && picked.length === boxes().length;
  };
  // ONE-CLICK PROBE SELECT (fleet parity, 2026-10-18). The other five admin consoles carry a
  // "Select probes (N)" control; this one had only Select-all, so retiring probe workspaces here
  // meant ticking them one by one and a missed row survived the sweep. The predicate is the SAME
  // one that badges the owner cell `probe` (isProbeOwner), so the button and the badge can never
  // disagree. A row with NO owner user is never selected — that is what keeps the portfolio/copy
  // rows (which the server refuses) out of the selection by construction. The write path is
  // unchanged: this only ticks boxes, "Delete selected" still does the POST.
  const probeIds = new Set(
    items.filter(t => isProbeOwner(String((t && (t.owner_email || t.email)) || '')))
      .map(t => String((t && t.id) || ''))
  );
  const probeBtn = document.getElementById('tnProbes');
  if (probeBtn) {
    probeBtn.disabled = probeIds.size === 0;
    probeBtn.textContent = `Select probes (${probeIds.size})`;
    probeBtn.onclick = () => {
      if (showProbesEl && !showProbesEl.checked) {
        // One click, not two: reveal the hidden probe rows, then tick them as soon as the rebuilt
        // table exists. sync() re-reads the DOM boxes each call, so the outer closure stays correct.
        showProbesEl.checked = true;
        loadTenantsTab();
        setTimeout(function () {
          boxes().forEach(b => { b.checked = probeIds.has(b.value); });
          sync();
        }, 80);
        return;
      }
      boxes().forEach(b => { b.checked = probeIds.has(b.value); });
      sync();
    };
  }
  if (all) all.addEventListener('change', () => { boxes().forEach(b => { b.checked = all.checked; }); sync(); });
  boxes().forEach(b => b.addEventListener('change', sync));

  if (btn) btn.onclick = async () => {
    const ids = boxes().filter(b => b.checked).map(b => b.value).filter(Boolean);
    if (ids.length === 0) return;
    if (!confirm(`Delete ${ids.length} workspace(s)? This cannot be undone.`)) return;
    btn.disabled = true;
    try {
      const r = await API.post('/admin/tenants/bulk-delete', { ids });
      const n = (r && typeof r.deleted === 'number') ? r.deleted : 0;
      const refused = (r && r.failed) || [];
      toast(`${n} workspace(s) deleted` + (refused.length ? ` — ${refused.length} refused or not found` : ''),
            refused.length ? 'warning' : 'success');
      if (refused.length && refused[0].error) toast(refused[0].error, 'error');
    } catch (e) {
      toast(e.message || 'Delete failed', 'error');
    }
    await loadTenantsTab();
  };

  sync();
}
TAB_RENDERERS['tenants'] = () => {
    return pageHeader('Workspaces', 'Customers on the platform — one row per workspace — select rows to retire them. Probe/test workspaces are hidden until you tick Show probe workspaces; your own portfolio companies live on Admin → Portfolio Companies, not here',
      '<label style="display:inline-flex;align-items:center;gap:6px;margin-right:12px;font-size:13px"><input type="checkbox" id="tnShowProbes"> Show probe workspaces</label> ' +
      '<span id="tnProbeHidden" class="badge badge-warning" style="display:none;margin-right:12px"></span> ' +
      '<span id="tnPortfolioHidden" class="badge badge-muted" style="display:none;margin-right:12px"></span> ' +
      // CSV of what the operator is LOOKING AT (2026-11-19): name, slug, owner, status, plan and the
      // created date of every row currently drawn — probe rows only when Show probe workspaces is
      // ticked, and the plan mix filter respected. Built from the table's own cells, so the file can
      // never disagree with the screen. Nothing new is read from the server.
      '<button class="btn btn-sm btn-outline" id="tnCsv" title="Download the rows currently shown as a spreadsheet file">⬇ Download CSV</button> ' +
      '<button class="btn btn-sm btn-outline" id="tnProbes" disabled>Select probes (0)</button> ' +
      '<button class="btn btn-danger btn-sm" id="tnDel" disabled>Delete selected</button>') +
    // THE PLAN MIX (2026-11-19). Filled by loadTenantsTab once every PLAN cell is painted: one chip
    // per plan with its workspace count, plus "no plan row", and pressing a chip filters the table to
    // those workspaces. Counts come from the same painted labels as the column, so a chip and the
    // rows under it can never disagree. Until now the operator had to read the column row by row to
    // answer "how many workspaces are actually on a paid tier?".
    '<div id="tnPlanMix" style="margin:0 0 12px"></div>' +
    card('New workspace',
      '<p class="form-hint" style="margin-top:0">Set a customer up by hand. The workspace is created on the free plan and the sign-in details are emailed to the address you type \u2014 you never see or choose the password.</p>' +
      '<div class="form-group"><label for="nwName">Workspace / customer name</label>' +
      '<input type="text" id="nwName" maxlength="120" placeholder="Albert Tire"></div>' +
      '<div class="form-group"><label for="nwEmail">Their email address (the sign-in goes here)</label>' +
      '<input type="email" id="nwEmail" maxlength="254" placeholder="owner@theircompany.com"></div>' +
      '<div id="nwResult" class="form-hint" role="status" aria-live="polite"></div>',
      '<button class="btn btn-primary" data-ops="workspace-create" onclick="createWorkspaceFromForm()">Create workspace and email the sign-in</button>') +
    '<div style="height:14px"></div>' +
    '<div id="tenantsTable"><div class="loading-wrap"><div class="spinner"></div> Loading workspaces...</div></div>';
  };

TAB_LOADERS['tenants'] = async () => { await loadTenantsTab(); };
