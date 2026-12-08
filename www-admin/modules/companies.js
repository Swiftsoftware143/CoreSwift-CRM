/* CoreSwift ADMIN console module: companies
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// Company create + editor — POST /api/companies and GET/PATCH /api/companies/{id} (kanban
// t_f582ff76). Both controls were toast-only: "+ Add Company" rendered three id-less inputs and
// its Save was closeModal();toast('Company added') — no request, no row — and the per-row Edit
// button was toast('Editing company: ' + id). A tenant could therefore neither create nor
// correct a company from this tab, although the API has always supported both.
const CO_FORM_FIELDS = [
  { key: 'name',          label: 'Company name *', id: 'Name',     type: 'text' },
  { key: 'domain',        label: 'Domain',         id: 'Domain',   type: 'text' },
  { key: 'industry',      label: 'Industry',       id: 'Industry', type: 'text' },
  { key: 'size',          label: 'Size',           id: 'Size',     type: 'text' },
  { key: 'phone',         label: 'Phone',          id: 'Phone',    type: 'text' },
  { key: 'email',         label: 'Email',          id: 'Email',    type: 'email' },
  { key: 'website',       label: 'Website',        id: 'Website',  type: 'url' },
  { key: 'address_line1', label: 'Address line 1', id: 'Addr1',    type: 'text' },
  { key: 'address_line2', label: 'Address line 2', id: 'Addr2',    type: 'text' },
  { key: 'city',          label: 'City',           id: 'City',     type: 'text' },
  { key: 'state',         label: 'State',          id: 'State',    type: 'text' },
  { key: 'postal_code',   label: 'Postal code',    id: 'Postal',   type: 'text' },
  { key: 'country',       label: 'Country',        id: 'Country',  type: 'text' },
  { key: 'description',   label: 'Description',    id: 'Description', type: 'textarea' },
  { key: 'notes',         label: 'Notes',          id: 'Notes',    type: 'textarea' },
];

function coModalValue(id) { const el = document.getElementById(id); return el ? el.value.trim() : ''; }

function coFieldHtml(prefix, f, val) {
  const v = (val === null || val === undefined) ? '' : String(val);
  const control = f.type === 'textarea'
    ? '<textarea rows="3" id="' + prefix + f.id + '">' + escapeHtml(v) + '</textarea>'
    : '<input type="' + f.type + '" id="' + prefix + f.id + '" value="' + escapeHtmlAttr(v) + '">';
  return '<div class="form-group"><label>' + f.label + '</label>' + control + '</div>';
}

function showAddCompanyModal() {
  showModal('Add Company',
    CO_FORM_FIELDS.map(f => coFieldHtml('coAdd', f, '')).join(''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="company-create" onclick="saveNewCompany()">Save</button>');
}

async function saveNewCompany() {
  const name = coModalValue('coAddName');
  if (!name) { toast('Company name is required', 'error'); return; }
  // POST /api/companies takes every profile column as OPTIONAL (CreateCompanyRequest; only `name`
  // is required), so blanks are omitted instead of stored as empty strings.
  const body = { name: name };
  CO_FORM_FIELDS.forEach(f => {
    if (f.key === 'name') return;
    const v = coModalValue('coAdd' + f.id);
    if (v) body[f.key] = v;
  });
  try {
    await API.post('/companies', body);
    closeModal();
    toast('Company created', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['companies']) TAB_LOADERS['companies']();
  } catch (e) {
    toast('Create failed: ' + e.message, 'error');
  }
}

let CO_EDIT = null;   // { id, orig } — the row the editor was opened on

// Company editor — GET /api/companies/{id} prefills it, PATCH /api/companies/{id} saves it.
// Until t_f582ff76 this was toast('Editing company: ' + id), so the row was unreadable and
// uneditable from the tab.
async function editCompany(id) {
  let c;
  try { c = await API.get('/companies/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load company: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Company not found', 'error'); return; }
  CO_EDIT = { id: id, orig: c };
  showModal('Edit Company',
    CO_FORM_FIELDS.map(f => coFieldHtml('coEdit', f, c[f.key])).join(''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="company-update" onclick="saveCompanyEdit()">Save</button>');
}

async function saveCompanyEdit() {
  const cur = CO_EDIT;
  if (!cur || !cur.id) { toast('No company selected', 'error'); return; }
  const name = coModalValue('coEditName');
  if (!name) { toast('Company name is required', 'error'); return; }
  // Only CHANGED fields are sent: PATCH binds every column as COALESCE($n, column)
  // (src/companies/handlers.rs::update), so NULL means "leave it alone" and an empty string is the
  // one value that CLEARS a text column. That is survivable here because `companies.domain` is
  // indexed but NOT unique — the contact editor's blank-email 500 (idx_contacts_tenant_email) has
  // no counterpart on this table (measured: \d companies).
  const body = {};
  CO_FORM_FIELDS.forEach(f => {
    const v = coModalValue('coEdit' + f.id);
    const raw = cur.orig[f.key];
    const was = (raw === null || raw === undefined) ? '' : String(raw);
    if (v !== was) body[f.key] = v;
  });
  if (!Object.keys(body).length) { closeModal(); toast('No changes to save', 'info'); return; }
  try {
    await API.patch('/companies/' + encodeURIComponent(cur.id), body);
    closeModal();
    toast('Company updated', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['companies']) TAB_LOADERS['companies']();
  } catch (e) {
    toast('Update failed: ' + e.message, 'error');
  }
}
// A money value as a person reads it: 1250 -> "$1,250.00", 0/null -> "—".
// Deals carry their own currency, so a GBP deal is not shown as dollars.
function coMoney(v, cur) {
  if (v === null || v === undefined || v === '') return '—';
  const n = Number(v);
  if (!isFinite(n)) return '—';
  const code = (cur || 'USD').toUpperCase();
  try {
    return n.toLocaleString(undefined, { style: 'currency', currency: code, maximumFractionDigits: 2 });
  } catch (e) {
    return code + ' ' + n.toFixed(2);
  }
}

// The company's own page — WHO WORKS HERE and WHAT IS BEING SOLD TO THEM.
// Until now the Companies tab ended at a count ("Acme Widgets Ltd 2 contacts") and an Edit modal:
// the people behind the number and the deals attached to the organisation were unreachable from
// the company you were looking at. GET /api/companies/{id} now carries both lists
// (src/companies/handlers.rs::get), so this pane is one round trip.
async function viewCompany(id) {
  let c;
  try { c = await API.get('/companies/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load company: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Company not found', 'error'); return; }

  const people = Array.isArray(c.contacts) ? c.contacts : [];
  const deals = Array.isArray(c.deals) ? c.deals : [];

  const facts = [c.industry, c.website, c.phone, c.email]
    .filter(v => v && String(v).trim())
    .map(v => escapeHtml(String(v)))
    .join(' · ');
  const head = '<div style="margin-bottom:12px;color:var(--text-secondary)">' +
    (facts || 'No company details yet.') + '</div>' +
    '<div style="margin-bottom:16px">' +
    '<strong>' + people.length + '</strong> ' + (people.length === 1 ? 'contact' : 'contacts') +
    ' · <strong>' + (c.open_deal_count || 0) + '</strong> open ' +
    ((c.open_deal_count === 1) ? 'deal' : 'deals') +
    ' worth <strong>' + coMoney(c.open_deal_value, (deals[0] && deals[0].currency) || 'USD') + '</strong>' +
    '</div>';

  const peopleRows = people.map(p => {
    const name = ((p.first_name || '') + ' ' + (p.last_name || '')).trim() || '—';
    return [
      escapeHtml(name),
      escapeHtml(p.title || '—'),
      escapeHtml(p.email || '—'),
      escapeHtml(p.phone || '—'),
      '<button class="btn btn-ghost btn-xs" onclick="closeModal();editContact(\'' + p.id + '\')">Open</button>'
    ];
  });
  const peopleHtml = peopleRows.length
    ? dataTable(['Name', 'Title', 'Email', 'Phone', ''], peopleRows, '')
    : '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">No contacts are linked to this company yet. A contact whose company name is this one appears here.</p></div></div>';

  const dealRows = deals.map(d => [
    escapeHtml(d.name || '—'),
    escapeHtml(d.stage_name || '—'),
    escapeHtml(coMoney(d.value, d.currency)),
    d.is_won ? 'Won' : (d.is_lost ? 'Lost' : 'Open'),
    escapeHtml(d.expected_close_date || '—')
  ]);
  const dealsHtml = dealRows.length
    ? dataTable(['Deal', 'Stage', 'Value', 'Status', 'Expected close'], dealRows, '')
    : '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">No deals for this company yet. A deal created with this company attached is listed here.</p></div></div>';

  const body = head +
    '<h4 style="margin:4px 0 8px">People</h4>' + peopleHtml +
    '<h4 style="margin:18px 0 8px">Deals</h4>' + dealsHtml;

  showModal(escapeHtml(c.name || 'Company'), body,
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary btn-sm" onclick="closeModal();editCompany(\'' + c.id + '\')">Edit company</button>',
    true);
}
window.viewCompany = viewCompany;

function filterCompanies(query) {
  const table = document.querySelector('#companiesTable table');
  if (!table) return;
  const rows = table.querySelectorAll('tbody tr');
  const q = query.toLowerCase();
  rows.forEach(row => {
    row.style.display = row.textContent.toLowerCase().includes(q) ? '' : 'none';
  });
}


// Ask the server who this session is, and reconcile the stored copy.
//
// Never throws into the boot path: a failed refresh must look like "no change", not like a failed
// login, or an API blip would log an operator out of a screen they are already using.
async function refreshWhoAmI() {
  try {
    const me = await API.get('/auth/me');
    if (!me || !me.team_member) return;
    const merged = Object.assign({}, me.team_member, { platform_admin: me.platform_admin === true });
    const before = JSON.stringify(STATE.user || {});
    STATE.user = merged;
    localStorage.setItem('crm_user', JSON.stringify(merged));
    if (JSON.stringify(merged) !== before) {
      // The menu, and anything else gated on the account, is rebuilt from the fresh answer.
      if (typeof renderSidebar === 'function') renderSidebar();
    }
  } catch (e) { /* keep the stored session; the next request will still be authorised or not */ }
}

// A stored token with a missing (or unreadable) profile copy is a LIVE operator session. Before
// 2026-11-29 the boot required both localStorage keys, so this browser got the sign-in screen while
// its token still worked. /api/auth/me names the operator (the same call refreshWhoAmI uses), a 401
// is the only answer that ends the session, and a network failure logs nobody out.
async function resumeOperator(token) {
  let me;
  try {
    const r = await fetch('/api/auth/me', { headers: { 'Authorization': 'Bearer ' + token } });
    if (r.status === 401) { logout(true); return; }
    if (!r.ok) return;
    me = await r.json();
  } catch (e) { return; }
  if (!me || !me.team_member) return;
  STATE.token = token;
  STATE.user = Object.assign({}, me.team_member, { platform_admin: me.platform_admin === true });
  try { localStorage.setItem('crm_user', JSON.stringify(STATE.user)); } catch (e) {}
  showApp();
  refreshWhoAmI();
}

// ========== INIT ==========
window.addEventListener('DOMContentLoaded', () => {
  const token = localStorage.getItem('crm_token');
  const userStr = localStorage.getItem('crm_user');
  if (token && userStr) {
    try {
      STATE.token = token;
      STATE.user = JSON.parse(userStr);
      showApp();
      // THE SERVER IS THE AUTHORITY ON WHO YOU ARE (measured 2026-11-20). This console trusted the
      // stored user blob for ever: an operator whose session was written before `platform_admin`
      // existed — or by an older build — saw NO admin menu (no Portfolio Companies, no Users) while
      // every /api/admin/* route would have answered 200 for them, and nothing on the page ever
      // refreshed it. A reload did not help; only a fresh login did. Now the boot asks /auth/me and
      // re-renders if the answer differs, so the menu follows the server instead of a stale copy.
      refreshWhoAmI();
    } catch(e) {
      logout(true);
    }
  } else if (token) {
    // A TOKEN WITH NO CACHED PROFILE IS A LIVE SESSION (2026-11-29). The boot used to require both
    // localStorage keys, so an operator whose cached blob was lost — a partial site-data clear that
    // kept crm_token, a blob written by an older build, an evicted key — got the sign-in screen
    // while the token still worked. The server names the operator; only a 401 ends the session.
    resumeOperator(token);
  }
  // Dismiss banner if it was dismissed
  if (localStorage.getItem('crm_banner_dismissed')) {
    document.getElementById('upgradeBanner').classList.add('dismissed');
  }
  // An impersonation session survives a reload: the operator must never lose the way back out of a
  // customer's workspace, and a screen with no banner would read as their own account.
  if (localStorage.getItem(IMP_ORIG_KEY) && STATE.token && STATE.user) {
    showImpersonationBanner(localStorage.getItem(IMP_NAME_KEY) || '');
  } else {
    // stale keys with no session: drop them rather than let the next load paint a banner over the login
    impRemoveBanner();
  }
});

// Close dropdown on outside click
document.addEventListener('click', e => {
  if (!e.target.closest('.dropdown')) {
    document.getElementById('userMenu').classList.remove('show');
  }
});

// ===== KEYBOARD SHORTCUTS (added 2026-08-21) =====
// Gmail-style navigation. ? = help. g + key = go to tab. single keys = quick actions.
(function () {
  if (window.__crmShortcutsInstalled) return;
  window.__crmShortcutsInstalled = true;

  var pendingG = null; // 'g' two-key navigation buffer
  var gTimer = null;

  // key -> { desc, fn }
  var NAV = {
    d: { desc: 'g d  → Dashboard', tab: 'dashboard' },
    c: { desc: 'g c  → Contacts', tab: 'contacts' },
    o: { desc: 'g o  → Companies', tab: 'companies' },
    p: { desc: 'g p  → Pipelines & Deals', tab: 'pipelines' },
    m: { desc: 'g m  → Campaigns', tab: 'campaigns' },
    l: { desc: 'g l  → Lists', tab: 'lists' },
    a: { desc: 'g a  → Analytics', tab: 'analytics' },
    r: { desc: 'g r  → Rules', tab: 'rules' },
    t: { desc: 'g t  → Tags', tab: 'tags' },
    s: { desc: 'g s  → Lead Scoring', tab: 'lead-scoring' },
    e: { desc: 'g e  → Email Templates', tab: 'email-templates' },
    i: { desc: 'g i  → Messages', tab: 'messages' },
    n: { desc: 'g n  → Notifications', tab: 'notifications' },
    x: { desc: 'g x  → Telnyx SMS/Voice', tab: 'telnyx' },
    k: { desc: 'g k  → Support Tickets', tab: 'tickets' },
    b: { desc: 'g b  → Private Email (Inbox)', tab: 'inbox' },
    y: { desc: 'g y  → Calendar', tab: 'calendar' },
    u: { desc: 'g u  → Bookings', tab: 'bookings' },
    q: { desc: 'g q  → AI Assistant', tab: 'ai-assistant' },
    g: { desc: 'g g  → Tracked Links', tab: 'tracked-links' },
    h: { desc: 'g h  → Checklists', tab: 'checklists' },
    w: { desc: 'g w  → Round Robin', tab: 'round-robin' },
    f: { desc: 'g f  → Profile', tab: 'profile' },
    z: { desc: 'g z  → Integration Center', tab: 'integrations' }
  };

  // single-key quick actions
  var ACTIONS = {
    c: { desc: 'c  → New Contact', fn: function () { showAddContactModal(); } },
    o: { desc: 'o  → New Company', fn: function () { showAddCompanyModal(); } },
    d: { desc: 'd  → New Deal', fn: function () { showAddDealModal(); } },
    l: { desc: 'l  → New List', fn: function () { showAddListModal(); } },
    t: { desc: 't  → New Tag', fn: function () { showAddTagModal(); } },
    k: { desc: 'k  → New Ticket', fn: function () { showAddTicketModal(); } },
    m: { desc: 'm  → Compose Message', fn: function () { showComposeModal(); } },
    p: { desc: 'p  → New Campaign', fn: function () { showAddCampaignModal(); } },
    e: { desc: 'e  → New Email Template', platformOnly: true, fn: function () { showAddTemplateModal(); } }
  };

  function isTyping(el) {
    if (!el) return false;
    var tag = (el.tagName || '').toLowerCase();
    var editable = el.isContentEditable || el.getAttribute && el.getAttribute('contenteditable') === 'true';
    return tag === 'input' || tag === 'textarea' || tag === 'select' || editable;
  }

  function modalOpen() {
    var el = document.getElementById('modalContainer');
    return !!(el && el.innerHTML && el.innerHTML.trim() !== '');
  }

  function clearG() { pendingG = null; if (gTimer) { clearTimeout(gTimer); gTimer = null; } }

  function toastShortcuts(list) {
    var rows = list.map(function (it) {
      var k = it.desc.split('→')[0].trim();
      var label = it.desc.indexOf('→') > -1 ? it.desc.split('→')[1].trim() : it.desc;
      return '<div class="shortcut-row" style="display:flex;justify-content:space-between;gap:20px;padding:6px 0;border-bottom:1px solid var(--border,#eee)">' +
        '<span style="color:var(--muted,#666)">' + escapeHtml(label) + '</span>' +
        '<code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">' + escapeHtml(k) + '</code></div>';
    }).join('');
    showModal('⌨️ Keyboard Shortcuts',
      '<div style="font-size:13px;max-height:60vh;overflow:auto">' + rows +
      '<div class="shortcut-row" style="padding:6px 0;border-bottom:1px solid var(--border,#eee)"><span style="color:var(--muted,#666)">Help — all shortcuts</span><code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">?</code></div>' +
      '<div class="shortcut-row" style="padding:6px 0"><span style="color:var(--muted,#666)">Close / cancel</span><code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">Esc</code></div>' +
      '</div>',
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
  }

  function focusSearch() {
    var first = document.querySelector('#tabPanels input[type="search"], #tabPanels input[placeholder*="earch"], #tabPanels input[placeholder*="Search"]');
    if (first) { first.focus(); return true; }
    return false;
  }

  document.addEventListener('keydown', function (e) {
    // Always allow Escape to close modal / clear g-buffer
    if (e.key === 'Escape') { clearG(); closeModal(); return; }

    if (isTyping(e.target)) return; // never hijack while typing

    // handle 'g' prefix
    if (pendingG) {
      var k2 = (e.key || '').toLowerCase();
      if (e.key === 'Escape' || e.key === '?' || e.key === 'g') { clearG(); }
      else if (NAV[k2]) {
        e.preventDefault(); e.stopPropagation();
        clearG();
        if (STATE && STATE.user) { switchTab(NAV[k2].tab); }
      } else { clearG(); return; }
      return;
    }

    var key = (e.key || '').toLowerCase();
    var ctrl = e.ctrlKey || e.metaKey;

    // '?' help
    if (e.key === '?' || (e.shiftKey && key === '/')) {
      e.preventDefault();
      toastShortcuts(Object.keys(NAV).map(function (k) { return NAV[k]; }).concat(
        Object.keys(ACTIONS).map(function (k) { return ACTIONS[k]; })
          .filter(function (it) { return !it.platformOnly || isPlatformUser(); })));
      return;
    }

    // '/' global search (non-shift)
    if (key === '/' && !e.shiftKey && !ctrl) {
      e.preventDefault();
      if (!focusSearch()) toastShortcuts([{ desc: 'No search box on this tab' }]);
      return;
    }

    // step through modal actions
    if (modalOpen()) return;

    if (key === 'g') {
      e.preventDefault(); pendingG = 'g';
      if (gTimer) clearTimeout(gTimer);
      gTimer = setTimeout(clearG, 1200);
      return;
    }

    if (!ctrl && ACTIONS[key]) {
      // A platform-only quick action (New Email Template -> POST /api/email-templates, which is
      // require_platform_admin) is not offered to a tenant: the keystroke used to open a modal whose
      // Save could only answer 403 "Insufficient permissions".
      if (ACTIONS[key].platformOnly && !isPlatformUser()) return;
      e.preventDefault();
      ACTIONS[key].fn();
    }
  });
})();
TAB_RENDERERS['companies'] = () => {
    return pageHeader('Companies', 'Organizations in your CRM',
      '<button class="btn btn-primary btn-sm" onclick="showAddCompanyModal()">+ Add Company</button>') +
    '<div class="search-bar"><input type="text" placeholder="Search companies..." oninput="filterCompanies(this.value)"></div>' +
    '<div id="companiesTable"><div class="loading-wrap"><div class="spinner"></div> Loading companies...</div></div>';
  };

TAB_LOADERS['companies'] = async () => {
    const companiesTableEl = document.getElementById('companiesTable');
    if (!companiesTableEl) return;
    try {
      const companies = famList(await API.get('/companies'), 'companies');
      let rows = [];
      if (Array.isArray(companies)) {
        rows = companies.slice(0, 50).map(c => [
          `<span style="cursor:pointer;text-decoration:underline" title="Open this company" onclick="viewCompany('${c.id}')">${escapeHtml(c.name || '—')}</span>`,
          escapeHtml(c.industry || '—'),
          escapeHtml(c.email || '—'),
          escapeHtml(c.website || '—'),
          c.contact_count || c.contacts_count || '0',
          // The Status cell that used to sit here is gone: it rendered `c.status || 'active'`,
          // a key GET /api/companies has never returned — `companies` has no `status` column and
          // `Company` (src/companies/models.rs) has no `status` field — so the badge showed the same
          // muted text on every row of every tenant. It is deliberately NOT re-fed from `is_active`:
          // the list (src/companies/handlers.rs:21) filters `WHERE is_active = true`, so a rendered
          // row is active by construction and a PATCH that clears it makes the row leave the table
          // (measured live). Removing the column is the honest arm (kanban t_4b1081bf).
          `<button class="btn btn-ghost btn-xs" onclick="viewCompany('${c.id}')">View</button>` +
          ` <button class="btn btn-ghost btn-xs" onclick="editCompany('${c.id}')">Edit</button>`
        ]);
      }
      companiesTableEl.innerHTML = dataTable(
        ['Name','Industry','Email','Website','Contacts',''], rows,
        'No companies yet. Add your first company.'
      );
    } catch(e) {
      companiesTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Companies endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
