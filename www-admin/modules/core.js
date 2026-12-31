/* CoreSwift ADMIN console module: core
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */




const STATE = {
  token: null,
  user: null,
  activeTab: 'dashboard',
  consoleMode: 'workspace',   // sidebar mode: 'workspace' | 'admin' (admin is platform-operator only; server enforces)
  sidebarCollapsed: false,
  planName: '',    // set by checkPlan() from the tenant's OWN plan row; '' = not known, never a guess
  planId: null,    // that plan's id — the upgrade modal's Current badge keys off this, not off a name
  providers: {},
  integrations: {}
};

const API = {
  async call(method, path, body) {
    const headers = { 'Content-Type': 'application/json' };
    if (STATE.token) headers['Authorization'] = `Bearer ${STATE.token}`;
    const opts = { method, headers };
    if (body) opts.body = JSON.stringify(body);
    const res = await fetch('/api' + path, opts);
    if (res.status === 401) { logout(true); throw new Error('Session expired'); }
    if (res.status === 402) {
      showUpgradeBanner();
      // The gate answers a HUMAN sentence on every module and every ceiling:
      //   {"code":402,"error":true,"message":"Support tickets is not available on your current plan.
      //    Upgrade to access it."}   (measured live 2026-10-16 on a free-plan workspace, /api/tickets,
      //    /api/automation/rules, /api/scoring/rules)
      // This console used to throw that away and raise the sentinel string 'Payment required', so the
      // Rules / Lead Scoring / Support Tickets panels printed the internal transport words to the
      // operator instead of naming the limit — the false-cause defect the tenant console
      // (www-app/coreswift) and the Round-robin / Checklists panels fixed with the same test. The
      // SENTINEL message is kept as-is so the callers that test it (rrErr / ckErr) behave exactly as
      // before; the sentence rides on `planMessage` and is read with `planGateText`.
      let planMessage = 'This feature is not included in your current plan. Upgrade to access it.';
      try {
        const d = await res.clone().json();
        const pick = [d.error, d.message, d.detail].find(v => typeof v === 'string' && v.trim());
        if (pick) planMessage = pick;
      } catch(_){}
      const err = new Error('Payment required');
      err.planGate = true;
      err.planMessage = planMessage;
      throw err;
    }
    if (!res.ok) {
      // 2026-11-18: the last resort a panel could fall back to was the transport's own
      // "HTTP 500", which names nothing a person can act on. Every other branch above prefers
      // the server's own sentence; when there ISN'T one, say what happened in plain words.
      let msg = res.status >= 500
        ? 'The server had a problem answering that. Please try again in a moment.'
        : res.status === 404
          ? 'That item could not be found.'
          : 'That request could not be completed.';
      // Failures answer {"error": true, "message": "<human text>"} (src/errors.rs) — a BOOLEAN
      // `error` flag with the text in `message`. Reading `e.error` first therefore threw the flag
      // and every failed request in this console reported the literal string "true" instead of the
      // reason (e.g. a refused checklist Start rendered as "Start failed: true"). Only strings are
      // usable text.
      try {
        const e = await res.json();
        const pick = [e.error, e.message, e.detail, e.error_description]
          .find(v => typeof v === 'string' && v.trim());
        msg = pick || msg;
      } catch(_){}
      throw new Error(msg);
    }
    return res.status === 204 ? null : res.json();
  },
  get(path) { return this.call('GET', path); },
  post(path, body) { return this.call('POST', path, body); },
  put(path, body) { return this.call('PUT', path, body); },
  patch(path, body) { return this.call('PATCH', path, body); },
  del(path) { return this.call('DELETE', path); }
};

// A 402 from API.call is the PLAN GATE, not a failed load — API.call keeps the sentinel message
// 'Payment required' (rrErr / ckErr test it) and carries the SERVER's own sentence on
// `err.planMessage`. Any panel that prints `e.message` raw therefore shows the operator the internal
// transport words instead of naming the limit. This returns the sentence to show; for every other
// failure it is the message unchanged, so it is safe to use in every catch block.
function planGateText(e) {
  if (e && e.planGate) return e.planMessage || 'This feature is not included in your current plan. Upgrade to access it.';
  return String((e && e.message) || e);
}

// Toast
function toast(msg, type='info') {
  const c = document.getElementById('toastContainer');
  const icons = { success:'✓', error:'✕', info:'ℹ', warning:'⚠' };
  const t = document.createElement('div');
  t.className = 'toast toast-'+type;
  t.innerHTML = `<span>${icons[type]||''}</span><span>${escapeHtml(msg)}</span><button class="toast-close" aria-label="Dismiss notification" onclick="this.parentElement.remove()">✕</button>`;
  c.appendChild(t);
  setTimeout(() => { if(t.parentElement) t.remove(); }, 5000);
}

function escapeHtml(s) {
  const d = document.createElement('div');
  d.textContent = s;
  return d.innerHTML;
}

// Human-readable labels for the user_role enum. The admin Users panel used to print the raw DB
// enum (`agency_admin`, `company_admin`, `team_member`, …) and, when a role was missing, fell
// back to the bare word "user" — so an operator read database internals instead of a role.
// Known values get a proper label; an unknown value is shown as-is (honest, no invented role);
// a MISSING one shows an em-dash, never a made-up "user".
const ROLE_LABELS = {
  owner: 'Owner', admin: 'Admin', super_admin: 'Super admin',
  agency_admin: 'Agency admin', client_admin: 'Client admin', company_admin: 'Company admin',
  team_member: 'Team member', member: 'Member', user: 'Member'
};
function roleLabel(r) {
  if (!r) return '—';
  return ROLE_LABELS[r] || r;
}

// Modal
function showModal(title, bodyHtml, footerHtml, large) {
  const c = document.getElementById('modalContainer');
  c.innerHTML = `
    <div class="modal-overlay" onclick="if(event.target===this)closeModal()">
      <div class="modal${large?' modal-lg':''}">
        <div class="modal-header">
          <h3>${title}</h3>
          <button class="btn-icon" aria-label="Close dialog" onclick="closeModal()">✕</button>
        </div>
        <div class="modal-body">${bodyHtml}</div>
        ${footerHtml ? `<div class="modal-footer">${footerHtml}</div>` : ''}
      </div>
    </div>`;
}
function closeModal() { document.getElementById('modalContainer').innerHTML = ''; }
async function doLogin() {
  if (loginBusy) return;
  const email = document.getElementById('loginEmail').value.trim();
  const password = document.getElementById('loginPassword').value;
  const errEl = document.getElementById('loginError');
  if (!email || !password) { errEl.textContent = 'Please enter email and password.'; errEl.style.display='block'; return; }
  loginBusy = true;
  try {
    const res = await fetch('/api/auth/login', {
      method: 'POST',
      headers: {'Content-Type':'application/json'},
      body: JSON.stringify({email, password})
    });
    if (!res.ok) {
      let msg = 'Invalid credentials';
      // The envelope is {"error": true, "message": "<human text>"} — `error` is a BOOLEAN, so
      // reading it first rendered every refusal as the literal string "true". Read strings only.
      try {
        const e = await res.json();
        const pick = [e.error, e.message, e.detail, e.error_description]
          .find(v => typeof v === 'string' && v.trim());
        msg = pick || msg;
      } catch(_){}
      throw new Error(msg);
    }
    const data = await res.json();
    STATE.token = data.access_token || data.token;
    // The API returns `team_member` and NEVER `user`, so `data.user || {...role:'agency_admin'}`
    // always fell through and stamped EVERY login as a platform admin — which silently
    // defeated the role-filtered nav (every tenant rendered the platform menu).
    // Read the real role; a missing role must never default to a platform one.
    const acct = data.team_member || data.user || {};
    STATE.user = Object.assign({ email: email, name: email.split('@')[0] }, acct);
    if (!STATE.user.role) STATE.user.role = 'member';
    localStorage.setItem('crm_token', STATE.token);
    localStorage.setItem('crm_user', JSON.stringify(STATE.user));
    showApp();
    toast('Welcome back, ' + (STATE.user.name || STATE.user.email), 'success');
  } catch(e) {
    errEl.textContent = e.message;
    errEl.style.display = 'block';
  } finally {
    loginBusy = false;
  }
}

// ── NIGHT / DAY MODE (David, 2026-11-21) ─────────────────────────────────────────────────────────
// The theme is one attribute on <html>, so every screen follows without a single component knowing
// about it. It is read from storage and applied in the <head> BEFORE the body paints: without that,
// a person who chose day mode gets a black flash on every reload, which reads as a broken setting.
var THEME_KEY = 'crm_theme';
function themeApply(name) {
  var t = (name === 'light') ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', t);
  try { localStorage.setItem(THEME_KEY, t); } catch (e) {}
  // And the SHARED value, so the choice made here holds on booking./inbox. and in the guides — the
  // cookie is the only store every *.coreswiftcrm.com origin can read (CEO correction, 2026-11-21).
  try { document.cookie = 'cs_theme=;path=/;max-age=0'; } catch (e) {}
  try { document.cookie = 'cs_theme=' + t + ';domain=coreswiftcrm.com;path=/;max-age=31536000;SameSite=Lax'; } catch (e) {}
  var b = document.getElementById('themeToggle');
  if (b) { b.textContent = (t === 'light') ? '\uD83C\uDF19' : '\uD83C\uDF12'; b.title = (t === 'light') ? 'Switch to night mode' : 'Switch to day mode'; }
  var s2 = document.getElementById('themeToggleSide');
  if (s2) s2.textContent = (t === 'light') ? '\uD83C\uDF19' : '\uD83C\uDF12';
}
function themeToggle() {
  themeApply(document.documentElement.getAttribute('data-theme') === 'light' ? 'dark' : 'light');
}
(function themeBoot() {
  // THE SHARED COOKIE WINS (CEO correction, 2026-11-21). This function runs AFTER the <head> boot, so
  // reading localStorage first here would undo a choice made on another CoreSwift address — which is
  // exactly what happened: pressing night on the booking page, then opening the console, answered day.
  var cookie = null;
  try { var m = document.cookie.match(/(?:^|;\s*)cs_theme=(dark|light)/); cookie = m ? m[1] : null; } catch (e) {}
  var saved = cookie;
  if (!saved) { try { saved = localStorage.getItem(THEME_KEY); } catch (e) {} }
  // Nothing anywhere: follow the operating system, so a Mac or Windows user in light mode is not
  // handed a black console on their first visit.
  if (!saved && window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches) saved = 'light';
  document.documentElement.setAttribute('data-theme', saved === 'light' ? 'light' : 'dark');
})();

// ── THE SETUP DOCUMENTS ARE READ INSIDE THE OPERATOR CONSOLE (kanban t_f0a1f538, 2026-12-01) ────
// The Admin Guide used to be a plain navigation to `/admin-guide.html` — a PUBLIC file that answered
// 200 with no session on four hosts (measured 2026-12-01). It is an operator runbook (deployment,
// signing keys, impersonation doors, API-key roles), so David's rule applies: setup documentation is
// NEVER before the login. The raw path is now 301'd to this console on every vhost, and the document is
// read here through the authenticated API (`/api/docs/admin-guide`) into an overlay in the console.
// A link BETWEEN documents re-routes into the same overlay instead of navigating to a closed path.
const DOC_TITLES = {
  guide: 'User guide', onboarding: 'The setup order that works', help: 'Help',
  'admin-guide': 'Admin guide'
};
const DOC_NAME_RE = /^(?:https?:\/\/[^/]+)?\/?(guide|onboarding|help|admin-guide)\.html(?:#.*)?$/;

function csDocOverlay() {
  let ov = document.getElementById('csDocOverlay');
  if (ov) return ov;
  ov = document.createElement('div');
  ov.id = 'csDocOverlay';
  ov.style.cssText = 'position:fixed;inset:0;z-index:99999;background:#fff;display:flex;flex-direction:column';
  ov.innerHTML =
    '<div style="display:flex;gap:8px;align-items:center;padding:10px 14px;border-bottom:1px solid #e5e7eb;background:#fff">' +
      '<strong id="csDocTitle" style="flex:1;font-size:15px;color:#16181d"></strong>' +
      '<button class="btn btn-secondary btn-sm" id="csDocClose" type="button">Close</button>' +
    '</div>' +
    '<iframe id="csDocFrame" title="Setup document" style="flex:1;width:100%;border:0"></iframe>';
  document.body.appendChild(ov);
  ov.querySelector('#csDocClose').addEventListener('click', function () { ov.remove(); });
  return ov;
}

// The document is same-origin (srcdoc), so its own links can be read and re-routed into the viewer
// instead of navigating to a path this app now closes on purpose.
function csBindDocLinks(frameDoc) {
  if (!frameDoc || frameDoc.__csDocBound) return;
  frameDoc.__csDocBound = true;
  frameDoc.addEventListener('click', function (e) {
    const a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!a) return;
    const m = DOC_NAME_RE.exec((a.getAttribute('href') || '').trim());
    if (!m) return;
    e.preventDefault();
    csOpenDoc(m[1]);
  });
}

async function csOpenDoc(name) {
  try {
    const res = await fetch('/api/docs/' + encodeURIComponent(name), {
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (res.status === 401) { toast('Sign in again to read the guide.', 'error'); return; }
    if (!res.ok) { toast('Could not open that document (' + res.status + ').', 'error'); return; }
    const html = await res.text();
    const ov = csDocOverlay();
    ov.querySelector('#csDocTitle').textContent = DOC_TITLES[name] || name;
    const frame = ov.querySelector('#csDocFrame');
    frame.onload = function () {
      try { csBindDocLinks(frame.contentDocument); } catch (e) { /* never block the document */ }
    };
    frame.srcdoc = html;
  } catch (e) { toast('Could not open that document: ' + e.message, 'error'); }
}

function logout(silent) {
  STATE.token = null;
  STATE.user = null;
  localStorage.removeItem('crm_token');
  localStorage.removeItem('crm_user');
  // Signing out while impersonating must drop the impersonation session too — leaving its keys
  // behind would show the red banner over the LOGIN screen on the next load.
  localStorage.removeItem(IMP_ORIG_KEY);
  localStorage.removeItem(IMP_NAME_KEY);
  localStorage.removeItem(IMP_ID_KEY);
  // THE BANNER IS PART OF THE SESSION, NOT PART OF THE PAGE (David, 2026-11-21). It is a fixed element
  // appended straight to <body>, so hiding #appWrap left it floating over the LOGIN screen — a red
  // bar saying "Viewing as <customer>" on a screen where nobody is signed in. Remove the element itself.
  impRemoveBanner();
  document.getElementById('appWrap').style.display = 'none';
  document.getElementById('loginScreen').style.display = 'flex';
  if (!silent) toast('Signed out', 'info');
}

function showApp() {
  document.getElementById('loginScreen').style.display = 'none';
  // `#appWrap` ships as <div id="appWrap" class="hidden" style="display:none">, and the stylesheet
  // has `.hidden{display:none!important}`. An inline style cannot beat `!important`, and this
  // function only cleared the inline one — so a SUCCESSFUL login hid the login card and left the
  // entire console at display:none: blank page, on login and on every reload (the DOMContentLoaded
  // restore calls this same function). Drop the class as well; that is the only thing that beats it.
  const wrap = document.getElementById('appWrap');
  wrap.classList.remove('hidden');
  wrap.style.display = '';
  document.getElementById('userEmail').textContent = STATE.user.email;
  // The visible label is the operator's NAME, not the raw address (kanban t_20261026-console-identity).
  const nameEl = document.getElementById('userName');
  if (nameEl) nameEl.textContent = STATE.user.name || STATE.user.email;
  paintAvatar();
  // The mode is remembered per browser; an admin screen always opens in Admin mode.
  try { STATE.consoleMode = localStorage.getItem('crm_console_mode') === 'admin' ? 'admin' : 'workspace'; } catch (e) { STATE.consoleMode = 'workspace'; }
  renderSidebar();
  // A link to one console module (?tab=<id>) must open THAT module. The sidebar
  // buttons call switchTab(id) directly, so a deep link was the only way in that silently fell back
  // to Dashboard — measured live 2026-12-08 on admin.coreswiftcrm.com: /?tab=tenants answered
  // "Dashboard", while clicking the same nav item answered "Workspaces". Honour the id only when it
  // is one THIS sidebar publishes (the same registries renderSidebar paints, with the ADMIN block
  // gated exactly as it is there), so an unknown or unauthorized id still lands on Dashboard and a
  // module page can never reach a screen the operator could not click.
  // The id is captured BEFORE the first switchTab: switchTab now keeps the address bar in step, so
  // it rewrites the query string and would erase ?tab= before it was ever read.
  let wantedTab = null;
  let wantedLibraryTab = null;
  try {
    const q = new URLSearchParams(window.location.search);
    wantedTab = q.get('tab');
    wantedLibraryTab = q.get('library');
  } catch (_) {}
  // CARD 20 — the admin login opens on Admin -> Analytics (company-wide). A named tab in the
  // address still wins; a non-operator always lands on their own account dashboard.
  switchTab((typeof isPlatformUser === 'function' && isPlatformUser() && !wantedTab && !wantedLibraryTab) ? 'admin-analytics' : 'dashboard');
  try {
    const known = ((typeof isPlatformUser === 'function' && isPlatformUser())
      ? allNavItems()
      : wsItems()).map(it => it.id);
    // The screens that moved into the Library module keep their old ids as deep links — a link
    // that names one opens Library on that tab. A Library link may also name the tab itself.
    if (typeof LIBRARY_TABS !== 'undefined') LIBRARY_TABS.forEach(function (t) { if (known.indexOf(t.id) < 0) known.push(t.id); });
    if (wantedLibraryTab && typeof libraryValidTab === 'function' && libraryValidTab(wantedLibraryTab)) STATE.libraryTab = wantedLibraryTab;
    if (wantedTab && known.indexOf(wantedTab) >= 0) switchTab(wantedTab);
  } catch (_) { /* a malformed query string must never block the console */ }
  checkPlan();
}

// Sidebar
function toggleSidebar() {
  STATE.sidebarCollapsed = !STATE.sidebarCollapsed;
  document.getElementById('sidebar').classList.toggle('collapsed', STATE.sidebarCollapsed);
  document.getElementById('mainWrap').classList.toggle('expanded', STATE.sidebarCollapsed);
  document.getElementById('collapseIcon').textContent = STATE.sidebarCollapsed ? '▶' : '◀';
}

function toggleUserMenu() {
  document.getElementById('userMenu').classList.toggle('show');
}
document.addEventListener('click', e => {
  if (!e.target.closest('.dropdown')) {
    document.getElementById('userMenu').classList.remove('show');
  }
});

// ===== SIDEBAR MENU DEFINITION — MODE SWITCHER (David fleet rule, 2026-12-15) =====
// The sidebar is a MODE SWITCHER, not one stacked list of every screen the software owns.
//   * My Workspace — what a signed-in account uses for its own workspace: a FLAT list in three
//     labelled sections (Overview (daily) / Workspace & Brand / Developer & Account), no accordion.
//   * Admin — platform operators only: an ACCORDION of six pillars, collapsed by default with the
//     pillar holding the open screen expanded.
// An operator sees the segmented toggle [ My Workspace ] | [ Admin ] at the top of the sidebar; a
// regular account never sees the toggle and never sees an admin entry. The SERVER refuses the admin
// routes on its own — the menu is not the gate. Profile lives in the avatar menu, never in the nav.
const WORKSPACE_MENU = [
  { section: 'Overview (daily)', items: [
    { id:'dashboard', icon:'📊', label:'Dashboard' },
    { id:'contacts', icon:'👥', label:'Contacts' },
    { id:'companies', icon:'🏢', label:'Companies' },
    { id:'deals', icon:'💰', label:'Deals' },
    { id:'pipelines', icon:'📈', label:'Pipelines & Deals' },
    { id:'tasks', icon:'✅', label:'Tasks' },
    { id:'tickets', icon:'🎫', label:'Support Tickets' },
    { id:'calendar', icon:'📅', label:'Calendar' },
    { id:'bookings', icon:'📆', label:'Bookings' },
    { id:'inbox', icon:'📬', label:'Private Email' },
    { id:'messages', icon:'💬', label:'Messages' },
    { id:'notifications', icon:'🔔', label:'Notifications' },
    { id:'ai-assistant', icon:'🤖', label:'AI Assistant' }
  ]},
  { section: 'Workspace & Brand', items: [
    { id:'campaigns', icon:'📢', label:'Campaigns' },
    { id:'lists', icon:'📋', label:'Lists' },
    // Analytics in My Workspace IS the dashboard analytics home (CARD 20); the old entry came out.
    { id:'rules', icon:'⚙️', label:'Rules' },
    { id:'tags', icon:'🏷️', label:'Tags' },
    { id:'lead-scoring', icon:'🎯', label:'Lead Scoring' },
    // LIBRARY — ONE module and ONE sidebar entry (David, 2026-12-15): the nav says "Library", the
    // page header says "Library", and Legal is the FIRST tab of the row across the top — not the
    // name of the module. Checklists (and the content screens) are tabs of this same module; their
    // old standalone sidebar lines are gone — one entry per screen. See modules/library.js.
    { id:'library', icon:'📚', label:'Library' },
    { id:'round-robin', icon:'🔄', label:'Round Robin' },
    { id:'tracked-links', icon:'🔗', label:'Tracked Links' },
    { id:'industries', icon:'🏭', label:'Industry Dashboards' },
    { id:'duplicates', icon:'🧭', label:'Possible Duplicates' },
    { id:'email-branding', icon:'🎨', label:'Email Branding' },
    { id:'do-not-mail', icon:'🚫', label:'Do not mail' },
    { id:'telnyx', icon:'📱', label:'Telnyx SMS/Voice' },
    { id:'comm-log', icon:'📜', label:'Communications Log' }
  ]},
  { section: 'Developer & Account', items: [
    { id:'integrations', icon:'🔌', label:'Integration Center' },
    { id:'mcp', icon:'🤖', label:'AI Tools (MCP)' },
    { id:'billing', icon:'💳', label:'Plans & Billing' }
  ]}
];

// Admin menu — the pillars CoreSwift really has (David, 2026-12-15). The six pillars are the
// layout vocabulary, not a quota: a pillar with no entries for this app is NOT in the list, and
// renderSidebar skips any pillar whose items array is empty, so an empty accordion cannot come
// back from a future edit. CoreSwift has no platform loyalty/rewards settings: programmes run in
// IncentiveSwift, connected per workspace from My Workspace -> Integration Center (admin guide).
const ADMIN_PILLARS = [
  { icon:'🧭', label:'Overview & Ops', items: [
    // CARD 20 — ADMIN ANALYTICS: the first screen in Admin mode. Company-wide numbers only.
    { id:'admin-analytics', icon:'📊', label:'Analytics' },
    { id:'portfolio', icon:'🏢', label:'Portfolio Companies' },
    { id:'monitoring', icon:'📡', label:'Monitoring' },
    { id:'audit-log', icon:'📝', label:'Audit Log' },
    { id:'test-rows', icon:'🧹', label:'Test Rows' },
    { id:'feedback', icon:'💬', label:'Feedback' }
  ]},
  { icon:'📣', label:'Campaigns & Engagement', items: [
    { id:'provisioning', icon:'🔑', label:'Tag Provisioning' },
    { id:'native-apps', icon:'📱', label:'Native Apps' },
    { id:'widgets', icon:'🧩', label:'Widgets' }
  ]},
  { icon:'✉️', label:'Audience & Comms', items: [
    { id:'email-templates', icon:'✉️', label:'Email Templates' },
    { id:'telnyx-admin', icon:'☎️', label:'Telnyx Admin' },
    { id:'email-admin', icon:'📧', label:'Private Email Admin' },
    { id:'system-email', icon:'📤', label:'System Email' }
  ]},
  { icon:'🏢', label:'Tenants & Billing', items: [
    { id:'tenants', icon:'🗂️', label:'Workspaces' },
    { id:'users', icon:'👥', label:'Users' },
    { id:'plan-requests', icon:'📥', label:'Plan Requests' },
    { id:'billing', icon:'💳', label:'Billing & Plans' },
    { id:'features-plans', icon:'🧩', label:'Modules & Plans' },
    { id:'price-list', icon:'🏷️', label:'Price List' },
    { id:'how-customers-pay', icon:'💳', label:'How Customers Pay' }
  ]},
  { icon:'🛠️', label:'System & Support', items: [
    { id:'configuration', icon:'⚙️', label:'Configuration' },
    { id:'training-admin', icon:'🎓', label:'Training library' }
  ]}
];

function wsItems() {
  const out = [];
  WORKSPACE_MENU.forEach(function (sec) { sec.items.forEach(function (it) { out.push(it); }); });
  return out;
}
function adminItems() {
  const out = [];
  ADMIN_PILLARS.forEach(function (p) { p.items.forEach(function (it) { out.push(it); }); });
  return out;
}
function allNavItems() { return wsItems().concat(adminItems()); }

function renderSidebar() {
  const nav = document.getElementById('sidebarNav');
  const sw = document.getElementById('consoleModeSwitch');
  const isPlatform = typeof isPlatformUser === 'function' && isPlatformUser();
  if (!isPlatform) STATE.consoleMode = 'workspace';
  if (STATE.consoleMode !== 'admin') STATE.consoleMode = 'workspace';

  // MODE SWITCHER — admins only. A regular account gets no toggle and no admin entries.
  if (sw) {
    if (isPlatform) {
      sw.style.display = '';
      sw.innerHTML =
        '<button type="button" class="mode-btn' + (STATE.consoleMode === 'workspace' ? ' active' : '') +
          '" data-mode="workspace" aria-pressed="' + (STATE.consoleMode === 'workspace') +
          '" onclick="setConsoleMode(\'workspace\')">My Workspace</button>' +
        '<button type="button" class="mode-btn' + (STATE.consoleMode === 'admin' ? ' active' : '') +
          '" data-mode="admin" aria-pressed="' + (STATE.consoleMode === 'admin') +
          '" onclick="setConsoleMode(\'admin\')">Admin</button>';
    } else {
      sw.style.display = 'none';
      sw.innerHTML = '';
    }
  }

  function leaf(it) {
    return `<button type="button" class="nav-item${STATE.activeTab===it.id?' active':''}" onclick="switchTab('${it.id}')" data-tab="${it.id}" aria-label="${it.label}">
        <span class="nav-icon">${it.icon}</span>
        <span class="nav-text">${it.label}</span>
      </button>`;
  }

  let h = '';
  if (STATE.consoleMode === 'admin') {
    ADMIN_PILLARS.forEach(function (p, i) {
      // A pillar with no entries for this app is not rendered at all — no empty accordion, no
      // explanatory note, no coming-soon line. (David, 2026-12-15)
      if (!p.items || !p.items.length) return;
      const gid = 'pillar-' + i;
      const open = p.items.some(function (it) { return it.id === STATE.activeTab; });
      h += `<button type="button" class="nav-item${open?' group-expanded':''}" onclick="toggleGroup('${gid}')" data-group="${gid}" aria-label="${p.label}" aria-expanded="${open}">
        <span class="nav-icon">${p.icon}</span>
        <span class="nav-text">${p.label}</span>
        <span class="nav-arrow">▶</span>
      </button>`;
      h += `<div class="nav-group-items${open?' expanded':''}" id="${gid}">`;
      p.items.forEach(function (c) { h += leaf(c); });
      h += '</div>';
    });
  } else {
    WORKSPACE_MENU.forEach(function (sec) {
      h += `<div class="nav-divider">${sec.section}</div>`;
      sec.items.forEach(function (it) { h += leaf(it); });
    });
  }
  nav.innerHTML = h;
}

// Switch the sidebar between its two modes. Admin is refused for a non-operator here AND on the
// server: every admin route answers 403 for a regular account.
function setConsoleMode(mode) {
  if (mode !== 'admin' && mode !== 'workspace') return;
  if (mode === 'admin' && !(typeof isPlatformUser === 'function' && isPlatformUser())) return;
  STATE.consoleMode = mode;
  try { localStorage.setItem('crm_console_mode', mode); } catch (e) {}
  const ids = (mode === 'admin' ? adminItems() : wsItems()).map(function (it) { return it.id; });
  renderSidebar();
  if (ids.indexOf(STATE.activeTab) < 0) switchTab(ids[0] || 'dashboard');
}

// ── FIND A SCREEN (2026-11-20) ───────────────────────────────────────────────────────────────
// 61 sidebar entries (54 for a customer) with no way to jump to one by name. This filters what is
// already rendered — it fetches nothing and stores nothing — and it remembers which groups were
// open so clearing the box gives the operator back exactly the sidebar they had.
function filterSidebar(raw) {
  const q = String(raw || '').trim().toLowerCase();
  const nav = document.getElementById('sidebarNav');
  if (!nav) return;
  const divider = nav.querySelectorAll('.nav-divider');
  const groups = Array.prototype.slice.call(nav.querySelectorAll('.nav-group-items'));
  const empty = document.getElementById('sidebarSearchEmpty');
  if (!q) {
    nav.querySelectorAll('.nav-item').forEach(function (el) { el.style.display = ''; });
    divider.forEach(function (el) { el.style.display = ''; });
    groups.forEach(function (g) {
      g.style.display = '';
      const wasOpen = !!(filterSidebar._open && filterSidebar._open[g.id]);
      g.classList.toggle('expanded', wasOpen);
      const btn = nav.querySelector('[data-group="' + g.id + '"]');
      if (btn) btn.classList.toggle('group-expanded', wasOpen);
    });
    if (empty) empty.style.display = 'none';
    filterSidebar._open = null;
    return;
  }
  if (!filterSidebar._open) {
    filterSidebar._open = {};
    groups.forEach(function (g) { filterSidebar._open[g.id] = g.classList.contains('expanded'); });
  }
  divider.forEach(function (el) { el.style.display = 'none'; });
  let shown = 0;
  nav.querySelectorAll('.nav-item[data-tab]').forEach(function (el) {
    const label = String(el.getAttribute('aria-label') || el.textContent || '').toLowerCase();
    const hit = label.indexOf(q) > -1;
    el.style.display = hit ? '' : 'none';
    if (hit) shown++;
  });
  groups.forEach(function (g) {
    const btn = nav.querySelector('[data-group="' + g.id + '"]');
    const groupLabel = btn ? String(btn.getAttribute('aria-label') || '').toLowerCase() : '';
    // A group whose own NAME matches keeps all of its screens: searching "admin" should show the
    // Admin Settings drawer, not hide it because no child is literally called "admin".
    const children = Array.prototype.slice.call(g.querySelectorAll('.nav-item[data-tab]'));
    if (groupLabel.indexOf(q) > -1) {
      children.forEach(function (el) { el.style.display = ''; shown++; });
    }
    const any = children.some(function (el) { return el.style.display !== 'none'; });
    g.style.display = any ? '' : 'none';
    g.classList.toggle('expanded', any);
    if (btn) {
      btn.style.display = any ? '' : 'none';
      btn.classList.toggle('group-expanded', any);
    }
  });
  if (empty) empty.style.display = shown ? 'none' : '';
}

// "/" jumps to the box from anywhere except a field the user is already typing in.
document.addEventListener('keydown', function (e) {
  if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return;
  const t = e.target;
  if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) return;
  const box = document.getElementById('sidebarSearch');
  if (!box) return;
  e.preventDefault();
  box.focus();
  box.select();
});

function toggleGroup(gid) {
  const items = document.getElementById(gid);
  const btn = document.querySelector(`[data-group="${gid}"]`);
  if (!items) return;
  const isExpanded = items.classList.toggle('expanded');
  if (btn) {
    btn.classList.toggle('group-expanded', isExpanded);
    btn.setAttribute('aria-expanded', isExpanded ? 'true' : 'false');
  }
  // An accordion pillar closes its siblings, so one pillar is open at a time.
  if (isExpanded && String(gid).indexOf('pillar-') === 0) {
    const nav = document.getElementById('sidebarNav');
    if (nav) nav.querySelectorAll('.nav-group-items').forEach(function (g) {
      if (g.id === gid) return;
      g.classList.remove('expanded');
      const b2 = nav.querySelector('[data-group="' + g.id + '"]');
      if (b2) { b2.classList.remove('group-expanded'); b2.setAttribute('aria-expanded', 'false'); }
    });
  }
  if (!STATE.expandedGroups) STATE.expandedGroups = {};
  STATE.expandedGroups[gid] = isExpanded;
}

function switchTab(tabId) {
  // The old standalone Analytics line is gone in BOTH modes (CARD 20): its deep link opens the
  // dashboard, which is the account analytics home.
  if (tabId === 'analytics') tabId = 'dashboard';
  // The content screens are tabs of the Library module now (David, 2026-12-15): an old sidebar id,
  // shortcut, bookmark or link that names one opens Library on that tab instead of a dead id.
  if (typeof libraryLegacyAlias === 'function') {
    var libTab = libraryLegacyAlias(tabId);
    if (libTab) { STATE.libraryTab = libTab; tabId = 'library'; }
  }
  STATE.activeTab = tabId;
  const tabLabel = getTabLabel(tabId);
  document.getElementById('pageTitle').textContent = tabLabel;
  // The browser tab names the screen that is open (fleet naming rule, 2026-12-15): Library in the
  // sidebar, the page header AND the browser tab title. Same shape as the tenant console's shell.
  document.title = tabLabel + ' · CoreSwift CRM';
  // The sidebar mode follows the screen: an admin screen lives in Admin mode, a workspace screen
  // in My Workspace; a screen in both keeps the mode the person chose. A regular account is never
  // switched into Admin.
  const inAdmin = adminItems().some(function (it) { return it.id === tabId; });
  const inWs = wsItems().some(function (it) { return it.id === tabId; });
  const platform = typeof isPlatformUser === 'function' && isPlatformUser();
  if (STATE.consoleMode === 'admin' && !inAdmin && inWs) STATE.consoleMode = 'workspace';
  if (STATE.consoleMode !== 'admin' && !inWs && inAdmin && platform) STATE.consoleMode = 'admin';
  // Update sidebar active
  document.querySelectorAll('.nav-item[data-tab]').forEach(el => {
    el.classList.toggle('active', el.dataset.tab === tabId);
  });
  // In Admin mode the active pillar is the one open — repaint the accordion around the new screen.
  if (STATE.consoleMode === 'admin' && typeof renderSidebar === 'function') renderSidebar();
  // Clicking any tab lands at the TOP of the screen (fleet rule, 2026-12-15): the reading pane
  // keeps its own scroll, so switching screens from halfway down a table used to show the bottom.
  try { const mc = document.getElementById('mainContent'); if (mc) mc.scrollTop = 0; } catch (_) {}
  try { window.scrollTo(0, 0); } catch (_) {}
  renderTab(tabId);
  // Keep the address bar on the screen that is open, so a reload and a copied link both come back
  // HERE. replaceState, not pushState: a screen switch is not a new history entry, so Back keeps its
  // meaning. The hash is preserved because this console deep-links a ticket through `#ticket=<uuid>`.
  // Measured 2026-12-08: a reload of Workspaces landed on Dashboard and the URL named no screen, so
  // no operator screen could be linked at all.
  try {
    const q = new URLSearchParams(window.location.search);
    if (tabId && tabId !== 'dashboard') q.set('tab', tabId); else q.delete('tab');
    const qs = q.toString();
    history.replaceState(null, '', window.location.pathname + (qs ? '?' + qs : '') + (window.location.hash || ''));
  } catch (_) { /* an address-bar update must never break a screen switch */ }
  // Fleet inline guide (FS-10 pattern): keep the contextual help on the tab that is open.
  // Inside the Library module the guide follows the open TAB, not just the module frame.
  if (window.inlineGuidePage) window.inlineGuidePage((tabId === 'library' && typeof libraryGuideKey === 'function') ? libraryGuideKey() : tabId);
  // Close user menu
  document.getElementById('userMenu').classList.remove('show');
}

function getTabLabel(id) {
  const all = allNavItems();
  for (const it of all) if (it.id === id) return it.label;
  return id.replace(/-/g,' ').replace(/\b\w/g,c=>c.toUpperCase());
}



// ===== UPGRADE BANNER =====
async function checkPlan() {
  try {
    // SOURCE OF TRUTH for "this workspace's plan": GET /api/billing/subscription answers the tenant's
    // OWN tenant_plans row and its plan_id IS the plan the account is on; a tenant with no row gets
    // the route's own declared default (default_plan = the Free row). The display NAME is then read BY
    // ID from GET /api/billing/plans/:id — never by position, never hardcoded. This replaces
    // plans.find(p => p.is_current || p.is_default) || plans[0], which fell back to plans[0] because no
    // plan carries is_current/is_default — every paid workspace was told it was on Free and upsold.
    // (GET /api/billing/features was measured as an alternative source and 404s for the 58 tenants with
    // no tenant_plans row, so it cannot be used here.)
    const sub = await API.get('/billing/subscription');
    const mine = (sub && sub.plan_id)
      ? await API.get('/billing/plans/' + sub.plan_id)
      : ((sub && sub.default_plan) || null);
    STATE.planId = (mine && mine.id) ? String(mine.id) : null;
    STATE.planName = (mine && mine.name) ? String(mine.name) : '';
    const label = document.getElementById('currentPlanName');
    if (label) label.textContent = STATE.planName;
    // The same REAL plan name, painted in the header next to the operator's name. Shown only when a
    // plan was actually read (STATE.planName === '' means "not known", never a guess): an unknown
    // tier leaves the badge hidden rather than inventing "Free" for a paid workspace.
    const hdr = document.getElementById('userPlanBadge');
    if (hdr) { hdr.textContent = STATE.planName || ''; hdr.style.display = STATE.planName ? '' : 'none'; }
    // The "You're on the X plan." half shows ONLY when a plan was really read: showUpgradeBanner()
    // also runs on the 402 path (API.call), before/without this, and may not claim a plan it never read.
    const wrap = document.getElementById('currentPlanWrap');
    if (wrap) wrap.style.display = STATE.planName ? '' : 'none';
    // the banner's whole job: upsell an account that really is on free/starter. Unknown -> silent.
    const tier = STATE.planName.toLowerCase();
    if ((tier === 'free' || tier === 'starter') && !localStorage.getItem('crm_banner_dismissed')) {
      showUpgradeBanner();
    }
  } catch(e) {
    // No source, no claim: with no plan read we name none, badge none and upsell none.
  }
}

function showUpgradeBanner() {
  // kanban cron 2026-11-19: a dismissal is the OPERATOR's answer and it must outrank the upsell —
  // the same fix the tenant console has carried since 2026-10-31. Every plan-gated call answers 402
  // and the 402 path in API.call() calls this function, so a Free workspace's gated calls re-showed
  // the banner AFTER the boot had applied the stored dismissal: measured live on
  // admin.coreswiftcrm.com (probe workspace, banner visible -> Dismiss -> hidden -> reload -> visible
  // with `crm_banner_dismissed` = 1). Respect the flag; the gated pane's own lock card still explains
  // the gate to whoever lands on it.
  if (localStorage.getItem('crm_banner_dismissed')) return;
  document.getElementById('upgradeBanner').classList.remove('dismissed');
}

function dismissBanner() {
  document.getElementById('upgradeBanner').classList.add('dismissed');
  localStorage.setItem('crm_banner_dismissed', '1');
}

async function openUpgradeModal() {
  let plansHtml = '<div class="loading-wrap"><div class="spinner"></div> Loading plans...</div>';
  showModal('Compare Plans', plansHtml, '', true);
  try {
    // same envelope: without the unwrap `plans.forEach` did not exist and the modal could not list a
    // single plan (it painted an error instead of "No plans available")
    const plans = famList(await API.get('/billing/plans'), 'plans');
    if (plans.length === 0) {
      document.querySelector('#modalContainer .modal-body').innerHTML = '<p class="empty-state">No plans available</p>';
      return;
    }
    plansHtml = '<div class="plans-grid">';
    plans.forEach(p => {
      // the workspace's OWN plan row decides the badge (STATE.planId from checkPlan); a name match can
      // badge two rows, and the plans[0] fallback badged Free for every tenant
      const isCurrent = String(p.id) === String(STATE.planId);
      const features = planFeatureList(p.features);
      plansHtml += `<div class="plan-card${isCurrent?' current':''}">
        ${isCurrent ? '<span class="badge badge-primary plan-badge">Current</span>' : ''}
        <div class="plan-name">${escapeHtml(p.name)}</div>
        ${planPriceHtml(p)}
        <ul class="plan-features">
          ${features.map(f => `<li class="check">✓ ${escapeHtml(f)}</li>`).join('')}
        </ul>
      </div>`;
    });
    plansHtml += '</div>';
    // No press on a non-current card: checkout and both provider webhooks are retired (t_0fe500d4)
    // and the plan writers are operator-only -- POST/PATCH /api/billing/subscription answers 403 for
    // every tenant token (t_8d91f70c) -- so a per-plan press could never complete a change. It used
    // to render with no handler at all (kanban t_fa43f3e8). The comparison is informational and
    // CoreSwift assigns the plan to the workspace (PUT /api/admin/tenants/:id/plan).
    plansHtml += '<p style="color:var(--text-secondary);font-size:13px;margin-top:14px;text-align:center">Plan changes are made by CoreSwift for your workspace \u2014 this comparison is informational.</p>';
    document.querySelector('#modalContainer .modal-body').innerHTML = plansHtml;
  } catch(e) {
    document.querySelector('#modalContainer .modal-body').innerHTML = `<p style="color:var(--error)">Failed to load plans: ${escapeHtml(planGateText(e))}</p>`;
  }
}

// ===== TAB RENDERING =====
function renderTab(tabId) {
  const container = document.getElementById('tabPanels');
  // Platform-only screens: a tenant that reaches one by the keyboard shortcut, an old hash or a
  // stale session gets a named refusal instead of a request that can only answer 403. Same idiom
  // the FunnelSwift console adopted for its own operator-only Email Templates screen.
  const PLATFORM_ONLY_TABS = ['email-templates', 'feedback', 'plan-requests', 'test-rows'];
  if (PLATFORM_ONLY_TABS.indexOf(tabId) >= 0 && !isPlatformUser()) {
    container.innerHTML = placeholderPanel(getTabLabel(tabId),
      'This screen is for platform administrators. Your account administrator keeps the mail templates.', '🔒');
    return;
  }
  const fn = TAB_RENDERERS[tabId];
  if (fn) {
    container.innerHTML = fn();
    // If there's an async loader, call it
    if (TAB_LOADERS[tabId]) {
      TAB_LOADERS[tabId]();
    }
    // CARD 20 — the module strip at the top of every module page (group tab one tap away).
    if (typeof window.csAnalyticsStrip === 'function') window.csAnalyticsStrip(tabId);
  } else {
    container.innerHTML = placeholderPanel(getTabLabel(tabId), 'This feature is under development.', '🚧');
  }
}

function placeholderPanel(title, desc, icon) {
  return `<div class="placeholder-panel">
    <div class="placeholder-icon">${icon||'🚧'}</div>
    <h3>${title}</h3>
    <p>${desc||'Configure this feature to get started.'}</p>
    <button class="btn btn-secondary" onclick="switchTab('integrations')">🔌 Open Integration Center</button>
  </div>`;
}

// Confirmation funnel: returns true/false when called without a callback, else runs the callback
// when confirmed (the two call shapes in the console's screens). MUST keep window.confirm — a
// rewrite that called itself would recurse forever.
function confirmThen(msg, fn) {
  const ok = window.confirm(msg);
  if (typeof fn === 'function') { if (ok) fn(); return; }
  return ok;
}

function pageHeader(title, desc, actions) {
  return `<div class="page-header">
    <h2>${title}</h2>
    ${desc ? `<p>${desc}</p>` : ''}
    ${actions ? `<div class="page-actions">${actions}</div>` : ''}
  </div>`;
}

function card(header, body, footer) {
  return `<div class="card">
    ${header ? `<div class="card-header">${header}</div>` : ''}
    ${body ? `<div class="card-body">${body}</div>` : ''}
    ${footer ? `<div class="card-footer">${footer}</div>` : ''}
  </div>`;
}

function dataTable(headers, rows, emptyMsg) {
  if (!rows || rows.length === 0) {
    return `<div class="card"><div class="card-body"><div class="empty-state">
      <div class="empty-icon">📭</div>
      <h3>No data yet</h3>
      <p>${emptyMsg || 'Nothing to display right now.'}</p>
    </div></div></div>`;
  }
  return `<div class="card"><div class="table-wrap"><table>
    <thead><tr>${headers.map(h => `<th>${h}</th>`).join('')}</tr></thead>
    <tbody>${rows.map(r => `<tr>${r.map(c => `<td>${c}</td>`).join('')}</tr>`).join('')}</tbody>
  </table></div></div>`;
}const TAB_RENDERERS = {};


function escapeHtmlAttr(str) {
  return String(str).replace(/&/g,'&amp;').replace(/"/g,'&quot;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
}const TAB_LOADERS = {};

function famList(res, key) {
  if (Array.isArray(res)) return res;
  if (res && Array.isArray(res[key])) return res[key];
  if (res && res.data && Array.isArray(res.data)) return res.data;
  return [];
}
function readFailed(what) {
  return 'We could not load ' + what + ' just now. Nothing was changed — reload the page to try again.';
}
function famErr(el, label, e) {
  // A 402 is the plan gate, not a failed load: name the limit (the SERVER's own sentence) instead
  // of printing the request's own words.
  if (e && e.planGate) {
    el.innerHTML = card(label, '<p style="color:var(--text-secondary)">\u{1F512} ' +
      escapeHtml(e.planMessage || 'This feature is not included in your current plan.') + '</p>');
    return;
  }
  el.innerHTML = card(label, '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed(String(label || 'this screen').toLowerCase())) + '</p>');
}

function fh(v) { return escapeHtml(String(v === null || v === undefined || v === '' ? '—' : v)); }
/* ---- Big pictures are shrunk in the browser before upload (2026-12-03) ------------------------
   The picture doors accept about 2 MB. A phone photo is 3-8 MB, so a customer who picked their own
   photo was told to "choose a smaller one" with no way to comply. Shrink instead: longest side
   1600 px, JPEG q0.85, quality stepped down until the blob fits. A file already small enough passes
   through untouched, so PNG transparency and GIF animation survive. */
function csShrinkImage(file, maxBytes, maxSide) {
  var LIMIT = maxBytes || 1800000;
  var SIDE = maxSide || 1600;
  if (!file || file.size <= LIMIT) return Promise.resolve(file);
  return new Promise(function (resolve) {
    var url = null, img = new Image();
    function done(blob) { try { if (url) URL.revokeObjectURL(url); } catch (_) {} resolve(blob || null); }
    img.onload = function () {
      try {
        var w = img.naturalWidth || img.width, h = img.naturalHeight || img.height;
        if (!w || !h) return done(null);
        var scale = Math.min(1, SIDE / Math.max(w, h));
        var cw = Math.max(1, Math.round(w * scale)), ch = Math.max(1, Math.round(h * scale));
        var canvas = document.createElement('canvas');
        canvas.width = cw; canvas.height = ch;
        var ctx = canvas.getContext('2d');
        if (!ctx) return done(null);
        ctx.fillStyle = '#ffffff'; ctx.fillRect(0, 0, cw, ch);
        ctx.drawImage(img, 0, 0, cw, ch);
        if (!canvas.toBlob) return done(null);
        var q = 0.85;
        (function attempt() {
          canvas.toBlob(function (blob) {
            if (!blob) return done(null);
            if (blob.size <= LIMIT || q <= 0.4) return done(blob);
            q -= 0.15; attempt();
          }, 'image/jpeg', q);
        })();
      } catch (_) { done(null); }
    };
    img.onerror = function () { done(null); };
    try { url = URL.createObjectURL(file); img.src = url; } catch (_) { done(null); }
  });
}
window.csShrinkImage = csShrinkImage;

// ===== DEEP LINKS =====
// A support notification's "View ticket" points at https://admin.<host>/#ticket=<uuid>, so the
// reader lands on the request itself instead of on the console's front screen. The console has no
// router: this reads the fragment once the console is actually rendered, opens the Support Tickets
// screen, and opens the ticket through the same openTicket() the row's View button calls. Signed
// out, it waits (the fragment survives sign-in), and it is bounded so a bad id cannot spin.
function csApplyDeepLink(attempt) {
  const m = (location.hash || '').match(/^#ticket=([0-9a-fA-F-]{36})$/);
  if (!m) return;
  if (!STATE.token) {
    if ((attempt || 0) < 120) setTimeout(function () { csApplyDeepLink((attempt || 0) + 1); }, 500);
    return;
  }
  const panels = document.getElementById('tabPanels');
  const rendered = panels && panels.innerHTML.trim() !== '';
  const ready = rendered && typeof switchTab === 'function' && typeof window.openTicket === 'function';
  if (!ready) {
    if ((attempt || 0) < 40) setTimeout(function () { csApplyDeepLink((attempt || 0) + 1); }, 250);
    return;
  }
  switchTab('tickets');
  setTimeout(function () {
    try { window.openTicket(m[1]); } catch (e) { console.warn('deep link: ticket not opened', e); }
  }, 300);
}
document.addEventListener('DOMContentLoaded', function () { setTimeout(function () { csApplyDeepLink(0); }, 200); });
window.addEventListener('hashchange', function () { csApplyDeepLink(0); });
