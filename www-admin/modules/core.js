/* CoreSwift ADMIN console module: core
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */




const STATE = {
  token: null,
  user: null,
  activeTab: 'dashboard',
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
  try { wantedTab = new URLSearchParams(window.location.search).get('tab'); } catch (_) {}
  switchTab('dashboard');
  try {
    const lists = (typeof isPlatformUser === 'function' && isPlatformUser())
      ? [...MENU, ...SETTINGS_MENU, ...ADMIN_MENU]
      : [...MENU, ...SETTINGS_MENU];
    const known = lists.flatMap(it => it.type === 'group' && it.children ? it.children.map(c => c.id) : [it.id]);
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

// ===== SIDEBAR MENU DEFINITION =====
const MENU = [
  { id:'dashboard', icon:'📊', label:'Dashboard' },
  { id:'contacts', icon:'👥', label:'Contacts' },
  // Pipeline cleanliness: GET /api/account-match/duplicates shipped with NO console screen, so
  // the only way to see two records for one person was psql. This is the read-only report it feeds.
  { id:'duplicates', icon:'🧭', label:'Possible Duplicates' },
  // The console screen for /api/industries (list, available, limit, activate, deactivate):
  // the backend shipped complete with NO screen, so an account's industry dashboards and the
  // plan's max_industries ceiling could only be read with psql.
  { id:'industries', icon:'🏭', label:'Industry Dashboards' },
  { id:'companies', icon:'🏢', label:'Companies' },
  { type:'group', icon:'💰', label:'Sales', children:[
    { id:'pipelines', icon:'📈', label:'Pipelines & Deals' }
  ]},
  { type:'group', icon:'📣', label:'Marketing', children:[
    { id:'campaigns', icon:'📢', label:'Campaigns' },
    { id:'lists', icon:'📋', label:'Lists' },
    { id:'analytics', icon:'📊', label:'Analytics' }
  ]},
  { type:'group', icon:'⚡', label:'Automation', children:[
    { id:'rules', icon:'⚙️', label:'Rules' },
    { id:'tags', icon:'🏷️', label:'Tags' },
    { id:'lead-scoring', icon:'🎯', label:'Lead Scoring' }
  ]},
  { type:'group', icon:'💬', label:'Communication', children:[
    { id:'messages', icon:'💬', label:'Messages' },
    { id:'notifications', icon:'🔔', label:'Notifications' },
    { id:'telnyx', icon:'📱', label:'Telnyx SMS/Voice' },
    { id:'comm-log', icon:'📜', label:'Communications Log' }
  ]},
  { id:'deals', icon:'💰', label:'Deals' },
  // The workspace task list (kanban t_97689541): where a hot lead's follow-up lands, and where a
  // person can put work by hand. The bar that raises them is editable on this same screen.
  { id:'tasks', icon:'✅', label:'Tasks' },
  { id:'tickets', icon:'🎫', label:'Support Tickets' },
  { type:'group', icon:'📬', label:'Inbox', children:[
    { id:'inbox', icon:'📬', label:'Private Email' }
  ]},
  { id:'calendar', icon:'📅', label:'Calendar' },
  { id:'bookings', icon:'📆', label:'Bookings' },
  { id:'ai-assistant', icon:'🤖', label:'AI Assistant' },
  { id:'tracked-links', icon:'🔗', label:'Tracked Links' },
  { type:'group', icon:'🔄', label:'Workflow', children:[
    { id:'checklists', icon:'✅', label:'Checklists' },
    { id:'round-robin', icon:'🔄', label:'Round Robin' }
  ]}
];

const SETTINGS_MENU = [
  { id:'profile', icon:'👤', label:'Profile' },
  // Per-tenant email branding (kanban t_feab8aff): the backend shipped with NO console screen —
  // brand_name / brand_color live in this account's `settings.email_branding`, and the logo bytes in
  // `tenant_logos`. It is the workspace's OWN identity on the mail it sends, so it belongs with the
  // tenant Settings menu rather than the platform Admin menu.
  { id:'email-branding', icon:'🎨', label:'Email Branding' },
  // Do not mail (2026-11-23). The backend has existed since the mail-compliance module shipped —
  // GET|POST /api/mail-compliance/suppressions, DELETE /suppressions/:id, GET /suppressions.csv and
  // /addresses.csv (src/mail_compliance/mod.rs) — and this console had NO screen for any of it, so
  // an operator could not see who asked to stop, could not add an address that asked by phone, and
  // could not lift one. A backend route with no UI is a defect by this fleet's rule, and it is the
  // customer's OWN list, so it belongs in Settings beside Email Branding.
  { id:'do-not-mail', icon:'🚫', label:'Do not mail' },
  { id:'integrations', icon:'🔌', label:'Integration Center' },
  // AI Tools (MCP) — 2026-11-19. The fleet MCP server answers six `coreswift_*` tools and
  // authenticates a customer with this workspace's own API key (its key_auth reads
  // personal_api_keys.key_hash), but this console — the ONLY place a CoreSwift customer can see
  // that key — had no MCP screen. Measured live: 127.0.0.1:8099/mcp tools/list.
  { id:'mcp', icon:'🤖', label:'AI Tools (MCP)' }
];

const ADMIN_MENU = [
  { id:'portfolio', icon:'🏢', label:'Portfolio Companies' },
  // Bulk retire (kanban t_ac2fe688): every workspace on the platform with a per-row checkbox, a
  // select-all header and ONE "Delete selected" control. Until now this console could LIST tenants
  // (the plan pickers read GET /api/admin/tenants) and had no way to remove one — clearing a
  // probe/junk workspace meant a psql session.
  // People and workspaces are TWO different screens and both are reachable (kanban t_d01de2ad).
  // This entry used to carry the label 'Users' while dispatching to the workspace list, so the
  // complete Users screen below (TAB_RENDERERS['users'] + TAB_LOADERS['users'] -> GET
  // /api/admin/users) had NO navigation entry and could not be opened at all.
  { id:'users', icon:'👥', label:'Users' },
  // Plan requests (kanban t_42872c18): one cross-tenant queue for every workspace asking for a
  // plan — filed at signup or from the customer console. It is a `tickets` row with
  // source='plan_request' and the plan in `plan_slug`, so it is NOT the Support Tickets tab:
  // that list is the OPERATOR's own workspace only and could never show a customer's ask.
  { id:'plan-requests', icon:'📥', label:'Plan Requests' },
  // THE CUSTOMER'S OWN WORDS (read, 2026-12-04): POST /api/feedback has been writing rows since
  // kanban B209 and the operator queue that reads them (TAB_RENDERERS['feedback'] +
  // GET/PATCH /api/feedback) has been in inbox-mail.js the whole time — but no menu entry ever
  // named it, so the ONLY "Feedback" link in this sidebar opened the marketing page at
  // swiftsoftware.net/coreswift-feedback, whose form is a `mailto:`. The working queue could be
  // reached only by typing the tab id. This is the entry that makes the queue one click away.
  { id:'feedback', icon:'💬', label:'Feedback' },
  // REMOVE TEST ROWS (kanban t_dcd01365): the standing cleanup David approved on 2026-11-30 —
  // a row that proves from itself that it is a test row may go without a per-row approval.
  // Dry run first, typed word to commit, tier C and machinery never selectable.
  { id:'test-rows', icon:'🧹', label:'Test Rows' },
  { id:'tenants', icon:'🗂️', label:'Workspaces' },
  { type:'group', icon:'💰', label:'Revenue', children:[
    { id:'billing', icon:'💳', label:'Billing & Plans' },
  ]},
  { type:'group', icon:'🔧', label:'Platform', children:[
    { id:'widgets', icon:'🧩', label:'Widgets' },
    { id:'webhooks', icon:'🔗', label:'Webhooks' },
    { id:'native-apps', icon:'📱', label:'Native Apps' },
    { id:'audit-log', icon:'📝', label:'Audit Log' },
    { id:'monitoring', icon:'📡', label:'Monitoring' }
  ]},
  { type:'group', icon:'📡', label:'Communication Admin', children:[
    // Platform-only, exactly like the rest of this menu: the template store
    // (/api/email-templates) is `require_platform_admin` (src/email_templates.rs), so a tenant
    // could never load the screen it used to be offered (403 "Insufficient permissions").
    { id:'email-templates', icon:'✉️', label:'Email Templates' },
    { id:'telnyx-admin', icon:'☎️', label:'Telnyx Admin' },
    { id:'email-admin', icon:'📧', label:'Private Email Admin' }
  ]},
  // The PLATFORM mail transport — the provider + credential every workspace without its own
  // sending identity falls back to. It lived only in the container environment until
  // kanban t_6a330ed2, so it could be neither seen nor rotated from here.
  { type:'group', icon:'📤', label:'Platform Email', children:[
    { id:'system-email', icon:'📤', label:'System Email' }
  ]},
  // Tag → free account (kanban t_e968e9ad): the switch that lets FunnelSwift mint a free account
  // in THIS app when a lead is tagged with it, and the plan those accounts are seated on. Ships ON
  // (code default) — an operator can turn it off here.
  { type:'group', icon:'🔑', label:'Provisioning', children:[
    { id:'provisioning', icon:'🔑', label:'Tag Provisioning' }
  ]},
  // The CoreSwift course (kanban t_98a8cc86): the LESSONS come from a private bucket and only an
  // operator may add one, so the screen lives behind the platform menu.
  { id:'training-admin', icon:'🎓', label:'Training library' },
  { id:'features-plans', icon:'🧩', label:'Modules & Plans' },
  // The price list, editable (2026-12-10): the catalogue could only be READ from here, so a
  // price, a tier's name or its on-sale switch was a SQL change. Backend routes existed since
  // 2026-11-27; this is the screen.
  { id:'price-list', icon:'🏷️', label:'Price List' },
  { type:'group', icon:'⚙️', label:'Admin Settings', children:[
    // HOW A CUSTOMER PAYS (kanban t_3f4c16a7). This install has no card till at all — a paid plan
    // is bought by asking — so the operator's own words are the only way a buyer learns where the
    // money goes. One box, published on the pricing page and the customer plan ladder.
    { id:'how-customers-pay', icon:'💳', label:'How Customers Pay' },
    { id:'configuration', icon:'⚙️', label:'Configuration' }
  ]},
  // The feedback queue is ONE entry, near the top of this menu ("THE CUSTOMER'S OWN WORDS",
  // kanban B209 / t_2b4e36f9). A second { id:'feedback' } used to close this array as well, so the
  // sidebar painted TWO identical "Feedback" buttons — measured live 2026-12-07 (53 nav items,
  // 52 unique ids). Do not re-add it here; switchTab('feedback') already has its entry.
];

function renderSidebar() {
  const nav = document.getElementById('sidebarNav');
  let h = '';
  function item(it, indent) {
    const isGroup = it.type === 'group';
    if (isGroup) {
      const gid = 'group-'+it.label.toLowerCase().replace(/[^a-z]/g,'');
      h += `<button type="button" class="nav-item" onclick="toggleGroup('${gid}')" data-group="${gid}" aria-label="${it.label}">
        <span class="nav-icon">${it.icon}</span>
        <span class="nav-text">${it.label}</span>
        <span class="nav-arrow">▶</span>
      </button>`;
      h += `<div class="nav-group-items" id="${gid}">`;
      it.children.forEach(c => item(c, true));
      h += '</div>';
    } else {
      h += `<button type="button" class="nav-item${STATE.activeTab===it.id?' active':''}" onclick="switchTab('${it.id}')" data-tab="${it.id}" aria-label="${it.label}">
        <span class="nav-icon">${it.icon}</span>
        <span class="nav-text">${it.label}</span>
      </button>`;
    }
  }
  MENU.forEach(it => item(it, false));
  h += '<div class="nav-divider">── SETTINGS ──</div>';
  SETTINGS_MENU.forEach(it => item(it, false));
  // Admin menu is for platform operators — the DB uses three admin vocabularies
  // ('agency_admin' for the platform admin, 'owner'/'admin' for tenant owners).
  // Platform operators ONLY. 'owner'/'admin' are TENANT-owner vocabularies above — every
  // real tenant user is 'owner', so including them exposed the whole platform menu
  // (Features & Plans, Site Configuration, Telnyx/Email admin, Billing, Users) to customers.
  // The server rejects them anyway (tenant -> 403 on the plan registry), so this was a UI
  // leak that dead-ends on an error, not an escalation. Keep tenant-visible items in MENU
  // or SETTINGS_MENU instead.
  //
  // The ROLE STRING is not authority either — it is the same vocabulary. The real flag is
  // `users.is_platform_admin`, resolved server-side from the token subject
  // (src/auth/platform_admin.rs), and the API hands it to the client in the login payload
  // (top level AND inside `team_member`). Measured 2026-09-22 19:1x: a user with
  // is_platform_admin = true but role 'owner' — i.e. ANY operator granted the documented way —
  // saw NO admin menu at all (no Modules & Plans, no Affiliates), before AND after a reload,
  // while every /api/admin/* route would have answered 200. The tenant shell
  // (www-app/coreswift) already resolved this the same way; this console had not.
  // An ABSENT field means UNKNOWN (a session stored before this shipped) and only then is the
  // old role list consulted, so an already-signed-in operator keeps their menu.
  const isPlatform = isPlatformUser();
  if (isPlatform) {
    h += '<div class="nav-divider">── ADMIN ──</div>';
    ADMIN_MENU.forEach(it => item(it, false));
  }
  nav.innerHTML = h;

  // Restore expanded groups
  document.querySelectorAll('.nav-group-items').forEach(g => {
    if (STATE.expandedGroups && STATE.expandedGroups[g.id]) {
      g.classList.add('expanded');
      const btn = g.previousElementSibling;
      if (btn) btn.classList.add('group-expanded');
    }
  });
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
  if (btn) btn.classList.toggle('group-expanded', isExpanded);
  if (!STATE.expandedGroups) STATE.expandedGroups = {};
  STATE.expandedGroups[gid] = isExpanded;
}

function switchTab(tabId) {
  STATE.activeTab = tabId;
  document.getElementById('pageTitle').textContent = getTabLabel(tabId);
  // Update sidebar active
  document.querySelectorAll('.nav-item[data-tab]').forEach(el => {
    el.classList.toggle('active', el.dataset.tab === tabId);
  });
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
  if (window.inlineGuidePage) window.inlineGuidePage(tabId);
  // Close user menu
  document.getElementById('userMenu').classList.remove('show');
}

function getTabLabel(id) {
  const all = [...MENU, ...SETTINGS_MENU, ...ADMIN_MENU];
  for (const it of all) {
    if (it.id === id) return it.label;
    if (it.type === 'group' && it.children) {
      for (const c of it.children) if (c.id === id) return c.label;
    }
  }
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
  } else {
    container.innerHTML = placeholderPanel(getTabLabel(tabId), 'This feature is under development.', '🚧');
  }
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
