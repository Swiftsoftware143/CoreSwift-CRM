/* CoreSwift console module: core
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */




const STATE = {
  token: null,
  user: null,
  activeTab: 'dashboard',
  portalUrl: '',   // CS-22: the client "My Support" URL, filled from GET /api/tickets
  ticketView: 'open',   // which saved view the ticket list is showing (server-side predicate)
  ticketQuery: '',      // the search box: a number, an email, a name or words from the subject
  sidebarCollapsed: false,
  planName: '',    // set by checkPlan() from the tenant's OWN plan row; '' = not known, never a guess
  // Tab id -> the module name this plan does NOT include (set by checkPlan from
  // GET /billing/entitlements). '' when the plan was never read, so nothing is claimed.
  planLocked: {},
  planId: null,    // that plan's id — the upgrade modal's Current badge keys off this, not off a name
  providers: {},
  integrations: {},
  workspace: null  // the account this session is working in {id,name,is_default}; set by loadWorkspaces()
};

// A module the account's plan does not include must not offer its own write action: the button
// can only answer 402. Measured 2026-10-16 in Chromium (Free account, app.coreswiftcrm.com): the
// Round Robin pane printed the lock AND its "+ New Team" opened a working Create form, whose POST
// was then refused — the customer filled in a form that could never save.
//
// Called from BOTH 402 doors: `API.call` and the Webhooks loader's own fetch (`err.locked`), which
// predates API.call and does not go through it. Gated on the pane body actually carrying the
// server's sentence, so a 402 raised by a single TILE (the dashboard's /tickets/stats) never hides
// a pane's unrelated actions. The observer re-applies the hide for a bounded window because a pane
// can render its lock and then re-render its own header, which would put the button straight back.
function hideLockedPaneActions(planMessage) {
  const panels = document.getElementById('tabPanels');
  if (!panels || !planMessage) return;
  const hide = function () {
    if ((panels.innerText || '').indexOf(planMessage) === -1) return;
    panels.querySelectorAll('.page-actions .btn').forEach(function (b) {
      // A control explicitly marked as navigation stays usable: the Support Tickets pane's
      // "My Support" opens the customer portal, whose intake is deliberately NOT plan-gated.
      if (b.hasAttribute('data-keep-on-lock')) return;
      if (b.style.display !== 'none') b.style.display = 'none';
    });
  };
  hide();
  const obs = new MutationObserver(hide);
  obs.observe(panels, { childList: true, subtree: true, characterData: true });
  setTimeout(function () { obs.disconnect(); }, 8000);
}

const API = {
  // Exchange the stored refresh token for a new access token. Returns true when the session was
  // extended, false when the refresh token is gone or refused (then the caller signs out).
  async tryRefresh() {
    let rt = null;
    try { rt = localStorage.getItem('crm_refresh'); } catch (_) { return false; }
    if (!rt) return false;
    try {
      const r = await fetch('/api/auth/refresh', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ refresh_token: rt })
      });
      if (!r.ok) return false;
      const d = await r.json();
      const tok = d.token || d.access_token || d.accessToken;
      if (!tok) return false;
      STATE.token = tok;
  csSyncSessionCookie(tok);
      localStorage.setItem('crm_token', tok);
      if (d.refresh_token) localStorage.setItem('crm_refresh', d.refresh_token);
      return true;
    } catch (_) { return false; }
  },
  async call(method, path, body) {
    const headers = { 'Content-Type': 'application/json' };
    if (STATE.token) headers['Authorization'] = `Bearer ${STATE.token}`;
    const opts = { method, headers };
    if (body) opts.body = JSON.stringify(body);
    let res = await fetch('/api' + path, opts);
    // ONE SILENT REFRESH (2026-11-21). POST /api/auth/refresh existed with no caller, so an
    // expiring token ended the session in the middle of a form. Try the refresh token once, replay
    // the request, and only sign out if THAT fails — a live session should not be interrupted by a
    // clock.
    if (res.status === 401 && !opts.__retried) {
      const fresh = await API.tryRefresh();
      if (fresh) {
        opts.__retried = true;
        headers['Authorization'] = `Bearer ${STATE.token}`;
        res = await fetch('/api' + path, opts);
      }
    }
    if (res.status === 401) { logout(true); throw new Error('Session expired'); }
    if (res.status === 402) {
      showUpgradeBanner();
      // The gate answers a human sentence on every module and every ceiling: "Support tickets is not
      // available on your current plan. Upgrade to access it." (measured 2026-10-11). That sentence
      // now goes on BOTH planMessage and message, so a panel or toast that prints e.message names the
      // limit instead of the old internal words "Payment required" — which a free-tier account used
      // to see on the Rules panel, on ticket creation and on the Industries ceiling toast (all three
      // measured in Chromium 2026-10-12). `planGate` is the flag to test; do NOT test the old string.
      let planMessage = 'This feature is not included in your current plan. Upgrade to access it.';
      try {
        const d = await res.clone().json();
        const pick = [d.error, d.message, d.detail].find(function (v) {
          return typeof v === 'string' && v.trim();
        });
        if (pick) planMessage = pick;
      } catch (_) {}
      const err = new Error(planMessage);
      err.planGate = true;
      err.planMessage = planMessage;
      hideLockedPaneActions(planMessage);
      throw err;
    }
    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      // Failures answer {"error": true, "message": "<human text>"} (src/errors.rs) — a BOOLEAN
      // `error` flag with the text in `message`. Reading `e.error` first therefore threw the flag
      // and every failed request in the account reported the literal string "true" instead of
      // the reason (e.g. 404 "No affiliate profile" rendered as "true"). Only strings are usable.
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

// `enabled === null` clears the override (the plan decides again). The server answers with the
// RESOLVED state, which is printed verbatim — the console never claims a grant it did not write.
// Operator-facing words, not schema words (David reads these panels).
function plainKey(key) {
  return String(key || '').replace(/_/g, ' ').replace(/\b[a-z]/g, function (c) { return c.toUpperCase(); });
}
function plainSource(source) {
  switch (source) {
    case 'tenant_override': return 'set for this account';
    case 'plan_module': return 'included in the plan';
    case 'plan_feature': return 'included in the plan';
    case 'no_plan': return 'no plan on this account';
    case 'unassigned': return 'not included in this plan';
    default: return String(source || '?');
  }
}
function plainStatus(status) {
  switch (status) {
    case 'active': return 'active';
    case 'trialing': return 'on trial';
    case 'past_due': return 'payment past due';
    case 'canceled': return 'cancelled';
    default: return String(status || '');
  }
}
function plainCycle(cycle) {
  switch (cycle) {
    case 'monthly': return 'billed monthly';
    case 'yearly': case 'annual': case 'annually': return 'billed yearly';
    default: return '';
  }
}
// What the operator reads: the plan by NAME, its state and how it is billed — never the slug.
function planLine(d) {
  if (!d) return 'none';
  if (d.plan) {
    const bits = [d.plan.name || plainKey(d.plan.slug)];
    const st = plainStatus(d.plan.status);
    if (st) bits.push(st);
    // A free plan is not billed, whatever cycle the row carries.
    const free = (d.plan.slug || '') === 'free' || /free/i.test(d.plan.name || '');
    const cycle = free ? '' : plainCycle(d.plan.billing_cycle);
    const line = bits.join(' · ');
    return cycle ? line + ' — ' + cycle : line;
  }
  return d.no_plan ? 'no plan — every feature is granted' : 'none';
}

// Toast
function toast(msg, type='info') {
  const c = document.getElementById('toastContainer');
  const icons = { success:'✓', error:'✕', info:'ℹ', warning:'⚠' };
  const t = document.createElement('div');
  t.className = 'toast toast-'+type;
  t.innerHTML = `<span>${icons[type]||''}</span><span>${escapeHtml(msg)}</span><button class="toast-close" onclick="this.parentElement.remove()">✕</button>`;
  c.appendChild(t);
  setTimeout(() => { if(t.parentElement) t.remove(); }, 5000);
}

function escapeHtml(s) {
  const d = document.createElement('div');
  d.textContent = s;
  return d.innerHTML;
}

// Tag chips carry a COLOUR THE USER PICKED, so a fixed white label cannot be guaranteed to clear
// WCAG AA: white on indigo-500 is 4.46:1 (axe, kanban t_ba8d1cbf). Pick the ink that actually has
// the higher contrast against the stored colour, so every chip a customer creates is readable in
// both themes. Unknown/non-hex values fall back to the theme accent.
function csBadgeInk(colour) {
  var c = String(colour || '').trim();
  if (!/^#[0-9a-fA-F]{6}$/.test(c)) return '#fff';
  function ch(i) { return parseInt(c.substr(i, 2), 16) / 255; }
  function lin(v) { return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }
  var L = 0.2126 * lin(ch(1)) + 0.7152 * lin(ch(3)) + 0.0722 * lin(ch(5));
  var whiteInk = 1.05 / (L + 0.05);        // contrast of #fff text on this colour
  var blackInk = (L + 0.05) / 0.05;        // contrast of #111827 text on this colour
  return blackInk >= whiteInk ? '#000000' : '#fff';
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
          <button class="btn-icon" onclick="closeModal()">✕</button>
        </div>
        <div class="modal-body">${bodyHtml}</div>
        ${footerHtml ? `<div class="modal-footer">${footerHtml}</div>` : ''}
      </div>
    </div>`;
  a11yBindLabels(c);
}
function closeModal() { document.getElementById('modalContainer').innerHTML = ''; }

/* The rules editor's modal shell. Kept beside closeModal so the two ways of opening a dialog in this file
 * stay in one place. */
function lsRulesModal() {
  showModal('Membership rules',
    // The list's own name, written by lsRules() once the read lands. This element was referenced
    // but never defined (found 2026-11-29 in the served bytes: the write threw, so the rules the
    // server returned were never painted AND Save rules posted an empty set over them).
    '<h3 id="lsRulesTitle" style="margin:0 0 6px;font-size:15px"></h3>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin-top:0">Every rule must match. Membership is ' +
      'recomputed as things happen &mdash; a deal, a tag, a lead score, an email opened or clicked, a reply, ' +
      'a confirmed booking, an edited contact &mdash; so the list maintains itself.</p>' +
    '<div id="lsRulesBody"></div>' +
    '<button class="btn btn-secondary btn-sm" style="margin-top:10px" onclick="lsAddRule()">Add a rule</button>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-secondary" onclick="lsEvaluateNow()">Evaluate now</button>' +
    '<button class="btn btn-primary" onclick="lsSaveRules()">Save rules</button>', true);
}

function a11yWords(id) {
  var s = String(id || '').replace(/^[a-z]{1,4}(?=[A-Z])/, '').replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/[_-]+/g, ' ').replace(/\s+/g, ' ').trim();
  return s ? s.charAt(0).toUpperCase() + s.slice(1) : '';
}
function a11yBindLabels(root) {
  if (!root || !root.querySelectorAll) return;
  root.querySelectorAll('label:not([for])').forEach(function (l) {
    if (l.querySelector('input,select,textarea')) return;   // wrapped label already names its control
    var n = l.nextElementSibling, hops = 0;
    while (n && hops < 3 && !/^(INPUT|SELECT|TEXTAREA)$/.test(n.tagName)) { n = n.nextElementSibling; hops++; }
    if (n && /^(INPUT|SELECT|TEXTAREA)$/.test(n.tagName) && n.id) l.setAttribute('for', n.id);
  });
  root.querySelectorAll('input,select,textarea').forEach(function (c) {
    if (c.type === 'hidden') return;
    if (c.getAttribute('aria-label') || c.getAttribute('aria-labelledby')) return;
    if (c.closest('label')) return;
    if (c.id && root.querySelector('label[for="' + c.id.replace(/"/g, '\\"') + '"]')) return;
    if (c.id && document.querySelector('label[for="' + c.id.replace(/"/g, '\\"') + '"]')) return;
    var word = a11yWords(c.id) || a11yWords(c.getAttribute('name')) || 'Field';
    c.setAttribute('aria-label', word);
  });
}
// Async panels (contact tags, integration targets, mail client) fill a loading placeholder AFTER
// showModal returned, so the render-time pass above never sees them. One childList observer sweeps
// whatever gets inserted; it watches childList only (never attributes), so the for/aria-label writes
// it makes cannot re-trigger it.
(function () {
  if (window.__crmA11yObserver) return;
  window.__crmA11yObserver = true;
  var queued = false;
  function sweep() { queued = false; try { a11yBindLabels(document); } catch (e) {} }
  function schedule() { if (queued) return; queued = true; setTimeout(sweep, 120); }
  try { new MutationObserver(schedule).observe(document.documentElement, { childList: true, subtree: true }); } catch (e) {}
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', schedule);
  else schedule();
})();

// Auth
// A sign-in must never post twice: Enter is now wired on both fields as well as the
// button, and a held key would otherwise fire a request per repeat.
let loginBusy = false;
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
  csSyncSessionCookie(data.access_token || data.token);
    // The API returns `team_member` and NEVER `user`, so `data.user || {...role:'agency_admin'}`
    // always fell through and stamped EVERY login as a platform admin — which silently
    // defeated the role-filtered nav (every tenant rendered the platform menu).
    // Read the real role; a missing role must never default to a platform one.
    const acct = data.team_member || data.user || {};
    STATE.user = Object.assign({ email: email, name: email.split('@')[0] }, acct);
    if (!STATE.user.role) STATE.user.role = 'member';
    localStorage.setItem('crm_token', STATE.token);
    // The sign-in response has always carried a refresh token and nothing stored it, so a session
    // simply DIED mid-work ("Session expired" - measured twice in one sitting). Keep it.
    try { if (data && data.refresh_token) localStorage.setItem('crm_refresh', data.refresh_token); } catch (_) {}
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
  // The brand accent's hover shade is derived from the theme, so re-derive it on every switch.
  if (typeof applyWorkspaceAccent === 'function') applyWorkspaceAccent(window.__csBrandStyle || null);
}
function themeToggle() {
  themeApply(document.documentElement.getAttribute('data-theme') === 'light' ? 'dark' : 'light');
}

// ── THE WORKSPACE'S OWN COLOUR, NOT OURS (kanban t_f621aa30, 2026-12-05) ────────────────────────
// Every primary button, active nav row, link and badge in this console was painted in our stock
// indigo, so an account branded red still looked like the unbranded product. The branding record
// already carries a contrast-checked palette (style.accent / style.on_primary / style.soft), so the
// console paints ITS OWN accent variables from that record. Indigo stays the fallback for an account
// that has never picked a colour, and the hover shade is derived per theme so a hovered button never
// goes muddy in day mode.
function csHex2rgb(h) {
  return [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
}
function csMixHex(hex, other, k) {
  var a = csHex2rgb(hex), b = csHex2rgb(other);
  var out = a.map(function (v, i) { return Math.round(v + (b[i] - v) * k); });
  return '#' + out.map(function (v) { return ('0' + v.toString(16)).slice(-2); }).join('');
}
function applyWorkspaceAccent(style) {
  window.__csBrandStyle = style || null;
  var root = document.documentElement;
  var accent = (style && /^#[0-9a-fA-F]{6}$/.test(style.accent || '')) ? style.accent : '';
  if (!accent) {
    // No colour picked: fall back to the shipped theme values, so an account that never chose one
    // is never left with the PREVIOUS tenant's accent after an account switch.
    root.style.removeProperty('--accent');
    root.style.removeProperty('--accent-hover');
    root.style.removeProperty('--accent-subtle');
    return;
  }
  var dark = root.getAttribute('data-theme') !== 'light';
  var rgb = csHex2rgb(accent);
  root.style.setProperty('--accent', accent);
  root.style.setProperty('--accent-hover', csMixHex(accent, dark ? '#ffffff' : '#000000', 0.18));
  root.style.setProperty('--accent-subtle', 'rgba(' + rgb.join(',') + ',' + (dark ? '0.16' : '0.10') + ')');
}
async function loadWorkspaceAccent() {
  try {
    var d = await API.get('/account/branding');
    if (d && !d.unbranded) applyWorkspaceAccent(d.style || null);
  } catch (e) { /* the stock accent is a fine answer when the record cannot be read */ }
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


// ===== THE COOKIE THE WEB SERVER CHECKS (David, 2026-11-26) =====
// The guides and the setup walk-through are static documents. A static request carries no Authorization
// header, so the app cannot tell a signed-in reader from a stranger - which meant the whole setup
// documentation was readable before anybody logged in. So the session token is mirrored into a cookie and
// nginx asks the app about it before serving those pages. It is written on every path that sets a token,
// and cleared on logout, so the two can never disagree for longer than one request.
function csSyncSessionCookie(token) {
  try {
    if (token) {
      document.cookie = 'cs_token=' + encodeURIComponent(token) + '; path=/; max-age=43200; Secure; SameSite=Lax';
    } else {
      document.cookie = 'cs_token=; path=/; max-age=0; Secure; SameSite=Lax';
    }
  } catch (e) { /* a blocked cookie must never break the console */ }
}

// ── THE SETUP DOCUMENTS ARE READ INSIDE THE CONSOLE (2026-11-29) ─────────────────────────────
// These three documents used to open in a new tab as a blob URL, and every link BETWEEN them died:
// the guide links `/onboarding.html`, and the web server closes that path on purpose (the setup
// docs must not be readable before login), so a reader who pressed "The setup order that works"
// was answered 404 by this app's own vhost — measured live 2026-11-29 on app.coreswiftcrm.com for
// anon AND for a caller carrying the session cookie, while `/api/docs/guide` (200) carried the
// dead href. The document now renders in an overlay INSIDE the console and a click on any of the
// three names opens that document in the same overlay: the session door is the only one that works.
const DOC_TITLES = { guide: 'User guide', onboarding: 'The setup order that works', help: 'Help' };
const DOC_NAME_RE = /^(?:https?:\/\/[^/]+)?\/?(guide|onboarding|help)\.html(?:#.*)?$/;

function csDocOverlay() {
  let ov = document.getElementById('csDocOverlay');
  if (ov) return ov;
  ov = document.createElement('div');
  ov.id = 'csDocOverlay';
  ov.style.cssText = 'position:fixed;inset:0;z-index:99999;background:#fff;display:flex;flex-direction:column';
  ov.innerHTML =
    '<div style="display:flex;gap:8px;align-items:center;padding:10px 14px;border-bottom:1px solid #e5e7eb;background:#fff">' +
      '<strong id="csDocTitle" style="flex:1;font-size:15px"></strong>' +
      '<button class="btn btn-secondary btn-sm" id="csDocClose" type="button">Close</button>' +
    '</div>' +
    '<iframe id="csDocFrame" title="Setup document" style="flex:1;width:100%;border:0"></iframe>';
  document.body.appendChild(ov);
  ov.querySelector('#csDocClose').addEventListener('click', function () { ov.remove(); });
  return ov;
}

// The document is same-origin (srcdoc), so its own links can be read and re-routed into the
// viewer instead of navigating to a path this app answers 404 for.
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
  // Server-side session invalidation. POST /api/auth/logout blacklists this token in
  // Redis for its remaining TTL; clearing the token client-side alone left the session
  // replayable until it expired. Fire-and-forget with keepalive: the local state MUST be
  // cleared even if the call fails (a dead backend must never trap the user in the shell),
  // and keepalive lets the request outlive the page transition.
  if (STATE.token) {
    try {
      fetch('/api/auth/logout', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + STATE.token },
        keepalive: true
      }).catch(function(){});
    } catch (_) { /* never block sign-out */ }
  }
  stopNotifPoll();
  csSupportChatUnload();
  STATE.token = null;
  csSyncSessionCookie(null);
  STATE.user = null;
  localStorage.removeItem('crm_token');
  localStorage.removeItem('crm_user');
  // The impersonation label is session state; leaving it behind describes a session that has ended.
  localStorage.removeItem('crm_impersonating');
  document.getElementById('appWrap').style.display = 'none';
  document.getElementById('loginScreen').style.display = 'flex';
  if (!silent) toast('Signed out', 'info');
}

// ── SESSION RECONCILE ON BOOT (cron 2026-11-26) ────────────────────────────────────────────────
// `crm_user` is a CACHE of who the server said this person was at their last sign-in. Roles, the
// platform-admin flag, the display name and the avatar are all decided server-side and can change
// afterwards, and every reload used to re-read the same stale copy: measured 2026-11-26, a user
// granted platform admin (users.is_platform_admin=true) reloaded the console and saw NO ADMIN menu,
// because the stored blob still said platform_admin:false — the menu only came back after a fresh
// sign-in. Ask the server once per boot and repaint when the answer differs. Best-effort by
// design: a transient failure keeps the cached session, and only a 401 (a genuinely dead token)
// ends it — this call must never be able to block a working console.
async function reconcileSession() {
  if (!STATE.token) return;
  // The analytics-only client login has its own screen (csAgencyClientBoot); the console's plan
  // and menu reconciliation does not apply to it and would call routes the server refuses.
  if (STATE.user && STATE.user.role === 'client_analytics') return;
  try {
    const res = await fetch('/api/auth/me', { headers: { 'Authorization': 'Bearer ' + STATE.token } });
    if (res.status === 401) { logout(true); return; }
    if (!res.ok) return;
    const d = await res.json();
    const m = d.team_member || d.user || d.account || null;
    if (!m) return;
    // The identity answer carries the account's real plan name, so the badge never waits on the
    // billing read to say which tier this account is on.
    paintPlanFromMe(d);
    const before = JSON.stringify(STATE.user);
    const next = Object.assign({}, STATE.user, {
      email: m.email != null ? m.email : STATE.user.email,
      name: (m.name != null && m.name !== '') ? m.name : STATE.user.name,
      role: m.role != null ? m.role : STATE.user.role,
      company: m.company !== undefined ? m.company : STATE.user.company,
      avatar_url: m.avatar_url !== undefined ? m.avatar_url : STATE.user.avatar_url,
      username: m.username !== undefined ? m.username : STATE.user.username,
      is_agency: m.is_agency !== undefined ? !!m.is_agency : STATE.user.is_agency
    });
    // The platform flag is authoritative from the TOP of the payload (resolved from the database by
    // the token subject), and falls back to the team_member copy only if the top field is absent.
    if (typeof d.platform_admin === 'boolean') next.platform_admin = d.platform_admin;
    else if (m.platform_admin !== undefined) next.platform_admin = m.platform_admin;
    if (d.account_id) next.account_id = d.account_id;
    else if (m.account_id) next.account_id = m.account_id;
    STATE.user = next;
    if (JSON.stringify(STATE.user) !== before) {
      try { localStorage.setItem('crm_user', JSON.stringify(STATE.user)); } catch (_) {}
      window.CS_ACCOUNT_ADMIN = ['owner','account_owner','admin','agency_admin'].indexOf(STATE.user.role) >= 0;
      paintAvatar();
      if (typeof renderSidebar === 'function') renderSidebar();
      if (typeof checkPlan === 'function') checkPlan();
    }
  } catch (_) { /* a failed reconcile must never break the console */ }
}

// A stored token with a missing (or unreadable) profile copy is a LIVE session. Before 2026-11-29
// the boot asked only localStorage, so such a browser got the sign-in screen while its token still
// worked. Here the SERVER names the person (/api/auth/me, the same call reconcileSession uses); a
// 401 is the only answer that ends the session, and a network failure never logs anybody out.
async function resumeFromServer(token) {
  let res;
  try {
    res = await fetch('/api/auth/me', { headers: { 'Authorization': 'Bearer ' + token } });
  } catch (e) { return; }                       // offline: keep the token, leave the sign-in screen up
  if (res.status === 401) { logout(true); return; }
  if (!res.ok) return;
  let d;
  try { d = await res.json(); } catch (e) { return; }
  const m = d.team_member || d.user || d.account || null;
  if (!m) return;
  STATE.token = token;
  csSyncSessionCookie(token);
  STATE.user = Object.assign({ role: 'member' }, m);
  // The platform flag is authoritative from the TOP of the payload (resolved from the database by
  // the token subject), the same rule reconcileSession applies.
  if (typeof d.platform_admin === 'boolean') STATE.user.platform_admin = d.platform_admin;
  try { localStorage.setItem('crm_user', JSON.stringify(STATE.user)); } catch (e) {}
  showApp();
  if (STATE.user.role === 'client_analytics') return;
  // The level is painted from THIS identity answer, so it cannot be blank while the person is known.
  paintPlanFromMe(d);
  reconcileSession();
}

// The plan badge's FALLBACK source (2026-12-11). GET /api/auth/me answers the account's real plan
// name — resolved the same two steps /api/billing/subscription uses — so the level can no longer be
// BLANK while identity is known, even when the billing read is refused (402/403) or slow. checkPlan()
// stays the authority and overwrites this when its own read lands; an empty string is never painted,
// so a tier nobody stored is never invented here either.
function paintPlanFromMe(d) {
  if (!d || STATE.planName) return;
  var name = typeof d.plan_name === 'string' ? d.plan_name.trim() : '';
  if (!name) return;
  STATE.planName = name;
  var label = document.getElementById('currentPlanName');
  if (label) label.textContent = name;
  var badge = document.getElementById('userPlanBadge');
  if (badge) { badge.textContent = name; badge.style.display = ''; }
  var wrap = document.getElementById('currentPlanWrap');
  if (wrap) wrap.style.display = '';
}

function showApp() {
  document.getElementById('loginScreen').style.display = 'none';
  // NOTE: #appWrap ships with class="hidden" and the stylesheet has
  // `.hidden{display:none!important}` — that !important beats any inline style, so clearing
  // the inline display alone left the whole account invisible (a blank dark page after every
  // login). Drop the class as well as the inline style.
  var appWrap = document.getElementById('appWrap');
  appWrap.classList.remove('hidden');
  appWrap.style.display = '';
  document.getElementById('userEmail').textContent = STATE.user.email;
  // The header's visible label is the person's NAME (the raw address is the fallback).
  var un = document.getElementById('userName');
  if (un) un.textContent = STATE.user.name || STATE.user.email || '';
  // A CLIENT ANALYTICS login (the SwiftImpact agency client's own dashboard, kanban t_000d7e38)
  // is NOT the account console: it paints the one read-only analytics screen and nothing else.
  // The server refuses every other route for this role; this keeps the console from calling them.
  if (STATE.user && STATE.user.role === 'client_analytics' && typeof window.csAgencyClientBoot === 'function') {
    window.csAgencyClientBoot();
    return;
  }
  // ONE answer the tab modules can read: is this person an account administrator? The server
  // enforces it (auth::middleware::require_account_admin_for); this only keeps a control that
  // would always be refused off the screen.
  window.CS_ACCOUNT_ADMIN = ['owner','account_owner','admin','agency_admin'].indexOf(STATE.user.role) >= 0;
  paintAvatar();
  renderSidebar();
  // Work waiting is visible from EVERY screen, not only after opening Tasks: the badge reads the
  // same count the Tasks tab reads, and stays silent (no number) when the read fails or is gated.
  refreshFollowupBadge();
  // Paint the account's own colour before the first screen, so the console never flashes our stock
  // indigo and then changes (t_f621aa30). Fire-and-forget: the stock accent is the fallback.
  loadWorkspaceAccent();
  // DEEP LINK (?tab=billing). The mail client's storage banner has to send an owner to the screen
  // that sells more storage; before this the console ignored the query string, so the only door was
  // "sign in, then find Plans & Billing yourself". Only a REAL tab id is honoured, so a typo can
  // never paint an empty screen.
  // The id is captured BEFORE the first switchTab: switchTab now keeps the address bar in step, so
  // it rewrites the query string and would erase ?tab= before it was ever read (measured 2026-12-08).
  let wantedTab = null;
  let wantedLibraryTab = null;
  try {
    const q = new URLSearchParams(window.location.search);
    wantedTab = q.get('tab');
    wantedLibraryTab = q.get('library');
  } catch (_) {}
  switchTab('dashboard');
  try {
    const known = [...MENU, ...SETTINGS_MENU, ...ADMIN_MENU, ...BOTTOM_MENU].flatMap(it => it.type === 'group' && it.children ? it.children.map(c => c.id) : [it.id]);
    // The screens that moved into the Library module keep their old ids as deep links — a link
    // that names one opens Library on that tab. A Library link may also name the tab itself.
    if (typeof LIBRARY_TABS !== 'undefined') LIBRARY_TABS.forEach(function (t) { if (known.indexOf(t.id) < 0) known.push(t.id); });
    if (wantedLibraryTab && typeof libraryValidTab === 'function' && libraryValidTab(wantedLibraryTab)) STATE.libraryTab = wantedLibraryTab;
    if (wantedTab && known.indexOf(wantedTab) >= 0) switchTab(wantedTab);
  } catch (_) { /* a malformed query string must never block the console */ }
  checkPlan();
  loadUsage();
  loadWorkspaces();
  loadNotifCount();
  startNotifPoll();
  showCheckoutReceipt();
  csSupportChatLoad();
}

// ── THE RECEIPT ON THE WAY BACK FROM A PAYMENT ────────────────────────────────────────────────
// The return hop sends the buyer to ?checkout=success|failed|cancelled&session_id=<our reference>
// (&rail=card|paypal). The page reads the sale back from the server — what was charged, the list
// price, the discount and the rail — and never names the gateway (a back-office fact, David
// 2026-12-11). The rail is in the query string because it is the buyer's OWN choice on this page;
// it is never stored, so the next purchase starts with the same two buttons.
async function showCheckoutReceipt() {
  let q;
  try { q = new URLSearchParams(window.location.search); } catch (_) { return; }
  const outcome = q.get('checkout');
  if (!outcome) return;
  const railWord = (r) => (r === 'paypal' ? 'PayPal' : 'card');
  if (outcome === 'cancelled') {
    toast('Payment cancelled — nothing was charged.', 'info');
    return;
  }
  const session = q.get('session_id');
  if (!session) { toast(outcome === 'failed' ? 'The payment did not go through. Nothing was charged.' : 'Payment received.', outcome === 'failed' ? 'error' : 'success'); return; }
  try {
    const r = await API.call('GET', '/billing/checkout/status?session=' + encodeURIComponent(session));
    const money = (c) => '$' + (Number(c || 0) / 100).toFixed(2);
    if (r && r.confirmed) {
      const off = Number(r.discount_cents || 0) > 0
        ? ' — ' + money(r.discount_cents) + ' off the ' + money(r.list_cents) + ' list price' : '';
      toast('Paid ' + money(r.amount_cents) + ' by ' + railWord(r.rail) + off + '.', 'success');
    } else {
      toast('We have not had the confirmation for the ' + money(r && r.amount_cents) + ' payment by '
        + railWord(r && r.rail) + ' yet — it will show as paid as soon as it is confirmed.', 'info');
    }
  } catch (_) {
    toast(outcome === 'failed' ? 'The payment did not go through. Nothing was charged.'
      : 'Payment received — the receipt will appear on this screen once it is confirmed.',
      outcome === 'failed' ? 'error' : 'success');
  }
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
// THE ? HELP MENU (David, 2026-12-29): the guide, the API reference, the setup order, the roadmap
// and what's new moved off the sidebar and under one button in the header.
function toggleHelpMenu() {
  const menu = document.getElementById('helpMenu');
  if (!menu) return;
  ['userMenu', 'wsMenu'].forEach(function (id) { const m = document.getElementById(id); if (m) m.classList.remove('show'); });
  menu.classList.toggle('show');
}
document.addEventListener('click', e => {
  if (!e.target.closest('.dropdown')) {
    document.getElementById('userMenu').classList.remove('show');
    document.getElementById('wsMenu').classList.remove('show');
    const hm = document.getElementById('helpMenu'); if (hm) hm.classList.remove('show');
  }
});

// ===== SIDEBAR MENU DEFINITION =====
// SIX COLLAPSIBLE GROUPS (David, 2026-12-29): Home, People, Sell, Market, Automate, Setup, in
// that order. Every screen that was here before is still here under its own name — nothing was
// removed or renamed and every link still opens what it opened. The old flat lines (Deals, Quotes,
// Products, Library...) and the old groups (Sales, Marketing, Automation, Communication, Inbox,
// Workflow) now sit INSIDE one of the six.
const MENU = [
  { type:'group', icon:'🏠', label:'Home', children:[
    { id:'dashboard', icon:'📊', label:'Dashboard' },
    { id:'inbox', icon:'📬', label:'Shared Inbox' },
    { id:'tasks', icon:'✅', label:'Tasks' },
    { id:'approvals', icon:'📥', label:'Approvals' },
  ]},
  { type:'group', icon:'👥', label:'People', children:[
    { id:'contacts', icon:'👥', label:'Contacts' },
    { id:'client-portal', icon:'🗂️', label:'Clients & portal' },
    { id:'duplicates', icon:'🧬', label:'Duplicates' },
    { id:'industries', icon:'🏭', label:'Industries' },
    { id:'agency', icon:'🤝', label:'Agency', agencyOnly:true },
  ]},
  // Sell and Market split in two (David, 2026-12-29, on Duet's reading): nine screens in one group
  // was a list to scroll, not a menu to scan. DEALS holds the money you are working (pipeline, the
  // deals themselves, the quotes, the products and the growth screen that feeds them); CUSTOMERS
  // holds the people you go after (the daily call list, the money left on the table, referrals and
  // the companies). CAMPAIGNS holds what you send out (the campaigns, the broadcast, the lists and
  // the analytics that measure them); SENDING holds the pipe those messages go through (messages,
  // notifications, the texting line, the tracked links and the sending domains).
  { type:'group', icon:'💰', label:'Deals', children:[
    { id:'pipelines', icon:'📈', label:'Pipelines & Deals' },
    { id:'deals', icon:'💰', label:'Deals' },
    { id:'quotes', icon:'🧾', label:'Quotes' },
    { id:'esign', icon:'✍️', label:'E-signatures' },
    // INVOICES AND PAYMENTS (kanban t_b921e0e6, Card 6): invoice records, the customer pay page,
    // recorded cash/cheque payments and shareable payment links.
    { id:'invoices', icon:'💵', label:'Invoices' },
    { id:'products', icon:'💳', label:'Products & Lifetime Value' },
    // SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the subscription book,
    // its reminder approval, the report and the customer's own page.
    { id:'subscriptions', icon:'🔁', label:'Subscriptions' },
    { id:'growth', icon:'🚀', label:'Growth' },
  ]},
  { type:'group', icon:'🤝', label:'Customers', children:[
    { id:'call-list', icon:'📞', label:'Call today' },
    { id:'money-left', icon:'💸', label:'Money left on the table' },
    // WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9).
    { id:'win-back', icon:'💤', label:'Win-back' },
    { id:'referrals', icon:'🎁', label:'Referrals' },
    { id:'companies', icon:'🏢', label:'Companies' },
  ]},
  { type:'group', icon:'📣', label:'Campaigns', children:[
    { id:'campaigns', icon:'📢', label:'Campaigns' },
    { id:'broadcast', icon:'📨', label:'Broadcast' },
    { id:'lists', icon:'📋', label:'Lists' },
    // Analytics is NOT a sidebar line (David, 2026-12-29): the analytics dashboard IS the home
    // screen (dashboard), so the standalone entry came out. The old deep link `?tab=analytics`
    // still lands on it — switchTab aliases it below.
  ]},
  { type:'group', icon:'📡', label:'Sending', children:[
    { id:'messages', icon:'💬', label:'Messages' },
    { id:'notifications', icon:'🔔', label:'Notifications' },
    { id:'telnyx', icon:'📱', label:'Telnyx SMS/Voice' },
    { id:'tracked-links', icon:'🔗', label:'Tracked Links' },
    { id:'email-settings', icon:'🌐', label:'Email Domains & Sending', roles:['owner','account_owner','admin','agency_admin'] },
  ]},

  { type:'group', icon:'⚡', label:'Automate', children:[
    { id:'rules', icon:'⚙️', label:'Rules' },
    // CARD 22 (kanban t_46b01067): the visual automation canvas — blocks joined by lines, the
    // template library, and today's rules moved onto the canvas. Sits first beside Rules: the
    // canvas is the builder, Rules stays as it was (INSTALL.md step 7 keeps Tags, Lead Scoring
    // and Round Robin untouched).
    { id:'canvas', icon:'🧩', label:'Canvas' },
    { id:'message-cap', icon:'🚦', label:'Message cap' },
    { id:'milestones', icon:'🏁', label:'Milestones' },
    { id:'tags', icon:'🏷️', label:'Tags' },
    { id:'lead-scoring', icon:'🎯', label:'Lead Scoring' },
    { id:'round-robin', icon:'🔄', label:'Round Robin' },
    { id:'agent', icon:'🤖', label:'Agent' },
    { id:'ai-assistant', icon:'🤖', label:'AI Assistant' },
  ]},
  { type:'group', icon:'⚙️', label:'Setup', children:[
    { id:'tickets', icon:'🎫', label:'Support Tickets' },
    { id:'ticket-routing', icon:'🧭', label:'Ticket Routing', roles:['owner','account_owner','admin','agency_admin'] },
    { id:'custom-objects', icon:'🧱', label:'Custom Objects' },
    { id:'library', icon:'📚', label:'Library' },
    { id:'booking', icon:'📅', label:'Booking' },
    { id:'bookings', icon:'🗂', label:'Bookings taken' },
    // CARD 21 (kanban t_92ce4d0a): the calendar add-on — round robin, a whole team together,
    // repeating visits, a service menu, seats, service-area routing, the dispatch queue, account
    // API keys, webhooks and iCal feed links. Sits beside Booking because it extends the SAME
    // calendars; a calendar with no staff and no services behaves exactly as today.
    { id:'calendar-options', icon:'🗓️', label:'Calendar options' },
    // SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16): the sponsorship book created
    // from each ad-slot booking, its ending reminders, the rebook link and the one Lapsed
    // Sponsors list. Sits with the booking screens it comes from.
    { id:'sponsorships', icon:'🤝', label:'Sponsorships' },
    // GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17): the bid book sorted by the next
    // deadline, its reminder days and the owner's own tasks.
    { id:'bids', icon:'🏛', label:'Government Bids' },
    // THE DISPATCH ARM (kanban t_e5e36ed6): the switch, the subcontractors and the colour-coded
    // job board — the screen for the /api/v1/jobs doors.
    { id:'dispatch', icon:'🚚', label:'Dispatch' },
    // THE TRASH (David 2026-12-31): deleted contacts and deals stay restorable for 30 days.
    { id:'trash', icon:'🗑', label:'Trash' },
  ]},
];

// MCP MOVED INTO SETTINGS (David, 2026-12-29): the bottom slot is gone. It sits inside the Settings
// group right after the Integration Center — same screen, same address, same access for every
// signed-in user. Every tool CoreSwift exposes is still a SELECT: there is no write door and no
// free-form SQL tool. The array is kept (empty) because the renderer, getTabLabel and the nav index
// all read it, and an empty list costs nothing.
const BOTTOM_MENU = [];

const SETTINGS_MENU = [
  { id:'profile', icon:'👤', label:'Profile' },
  // Billing & Plans for the CUSTOMER (2026-12-03). The screen was built for tenants —
  // GET /billing/plans, /billing/summary, /billing/credits/* and /v1/plan-requests are all
  // scoped to the session's own account — yet the only nav entry lived in ADMIN_MENU, so
  // an ordinary customer had NO way to open their bill, credits, plan list or request
  // history: only the dismissible upgrade banner and a gate's "View Plans" reached the
  // modal, and once the banner was dismissed the plan list was unreachable. It belongs in
  // the tenant's own Settings.
  { id:'billing', icon:'💳', label:'Billing & Plans' },
  // SETTINGS -> AI (kanban t_252d5e94): the provider registry screen — provider, model, key,
  // base URL for a custom endpoint, a Test that makes one real call, and the usage line.
  { id:'ai-settings', icon:'🧠', label:'AI' },
  { id:'integrations', icon:'🔌', label:'Integration Center' },
  { id:'mcp', icon:'🔌', label:'MCP' },
  // The visual field mapper (spec: docs/coreswift-data-mapping-spec-2026-11-13.md).
  // It sits with the Integration Center because it consumes the same per-app connections.
  { id:'data-mapping', icon:'🧩', label:'Data mapping' },
  // Booking engine (one model, three calendar types). Sits under Settings because it is
  // account configuration, not something a member touches.
  // TAB_RENDERERS['bookings'] and TAB_LOADERS['bookings'] have existed since the slot engine
  // landed, but no MENU entry ever pointed at them, so the bookings a customer actually made
  // (and the only Cancel control) were unreachable from the console (measured 2026-11-21).
  // Tenant-side team management. roles[] hides the nav entry from a 'member': the API
  // answers 403 for any non-owner/admin token, so offering it would only dead-end.
  // The SAME four account-admin roles the API's `is_account_admin` accepts — a bare
  // ['owner','admin'] pair hid this screen from every `agency_admin`/`owner`-variant token and
  // named a role the vocabulary does not carry.
  { id:'team', icon:'👥', label:'Team & Invites', roles:['owner','account_owner','admin','agency_admin'] },
  // Webhooks (kanban t_c6049ec8). The nav entry used to sit in ADMIN_MENU's Platform group, but
  // GET/POST/PATCH/DELETE /api/integrations/webhooks are scoped to the SIGNED-IN account's own
  // claims.aid (src/integrations/handlers.rs) and gated by the Enterprise-only `webhooks` module —
  // there is no platform-wide webhook list and no route that reads another account's endpoints.
  // A platform-operator-only screen therefore had nothing of its own to show and every press would
  // have hit the operator's OWN account. Tenant scope it is: this is the arm (a) decision.
  { id:'webhooks', icon:'🔗', label:'Webhooks' },
  // ONE branding record per account (David, 2026-11-30). Every surface reads it: the client
  // portal sign-in page, the portal, the booking page, transactional email and invoices.
  { id:'branding', icon:'🎨', label:'Branding' },
  // THE BUSINESS PROFILE (kanban t_f88afff0, David, 2026-12-08). The profile is the ONE record
  // every merge field reads (name, address, phone, website, logo, sender, links). The SIGNATURE
  // LIBRARY moved into the LIBRARY module's "Signatures" tab (David, 2026-12-15): it is typed-once
  // content, so its standalone sidebar line is gone.
  { id:'business-profile', icon:'🏢', label:'Business Profile' },
  // Mail compliance (kanban t_bec0f198): the delivery evidence, the per-account do-not-mail
  // list, its remove arm and the two CSV downloads. The API has shipped all of it since
  // migration 181 and no console screen called any of it. It sits with the account's OWN
  // settings because the suppression list is PER ACCOUNT (one customer's opt-out must never
  // silence another customer's mail to the same human).
  { id:'mail-compliance', icon:'🛡️', label:'Mail compliance' },
  // Consents (kanban t_fae4f6a9): the screen for the shared consent/suppression/identity
  // layer — find a person, read their permission grid and history, test one contact, record an
  // opt-out and (administrators) lift a suppression. It sits with the account's OWN settings
  // because every permission and suppression on it belongs to THIS account.
  { id:'consents', icon:'📋', label:'Consents' }
  // THE LIBRARY module is a top-level entry in MENU above (Legal is its first tab).
];

const ADMIN_MENU = [
  { id:'portfolio', icon:'🏢', label:'Portfolio Companies' },
  { id:'users', icon:'👥', label:'Users' },
  // POST /api/admin/chat-action + GET .../intents: three operator actions, one of which CREATES A
  // CUSTOMER ACCOUNT. Measured 2026-11-21: no console offered them and neither console could create
  // an account at all, so an operator capability existed only for curl.
  { id:'operator-actions', icon:'🛠', label:'Operator Actions' },
  // GET/PUT /api/admin/provisioning-config shipped with NO console caller (measured 2026-11-27): the
  // two knobs that decide whether an agreed tag mints a free account — and which plan it lands on —
  // were reachable only by curl. Two apps hand tags into this one, so the switch belongs on a screen.
  { id:'provisioning', icon:'🔗', label:'Tag Provisioning' },
  { type:'group', icon:'🔧', label:'Platform', children:[
    { id:'widgets', icon:'🧩', label:'Widgets' },
    { id:'native-apps', icon:'📱', label:'Native Apps' },
    { id:'audit-log', icon:'📝', label:'Audit Log' },
    { id:'monitoring', icon:'📡', label:'Monitoring' }
  ]},
  { type:'group', icon:'📡', label:'Communication Admin', children:[
    { id:'telnyx-admin', icon:'☎️', label:'Telnyx Admin' },
    { id:'email-admin', icon:'📧', label:'Private Email Admin' }
  ]},
  { id:'features-plans', icon:'🧩', label:'Features & Plans' },
  { type:'group', icon:'⚙️', label:'Admin Settings', children:[
    { id:'configuration', icon:'⚙️', label:'Configuration' }
  ]}
];


// ── PINNED SCREENS + REMEMBERED GROUPS (David, 2026-12-29) ────────────────────────────────
// A star on every screen puts it in a Pinned group at the top of the sidebar; clicking the star
// again takes it out. Which groups are open is remembered in this browser (like the day/night
// choice): it is a personal shortcut, not account data, so it never leaves the machine.
const NAV_BY_ID = {};
function csBuildNavIndex() {
  [...MENU, ...SETTINGS_MENU, ...ADMIN_MENU, ...BOTTOM_MENU].forEach(function (it) {
    if (it.type === 'group' && it.children) it.children.forEach(function (c) { NAV_BY_ID[c.id] = c; });
    else if (it.id) NAV_BY_ID[it.id] = it;
  });
}
csBuildNavIndex();

function csPins() {
  try { const a = JSON.parse(localStorage.getItem('crm_pinned_screens') || '[]'); return Array.isArray(a) ? a : []; }
  catch (e) { return []; }
}
function csTogglePin(id, ev) {
  if (ev && ev.stopPropagation) ev.stopPropagation();
  const a = csPins();
  const i = a.indexOf(id);
  if (i < 0) a.push(id); else a.splice(i, 1);
  try { localStorage.setItem('crm_pinned_screens', JSON.stringify(a)); } catch (e) {}
  if (a.length) { if (!STATE.expandedGroups) STATE.expandedGroups = {}; STATE.expandedGroups['group-pinned'] = true; csSaveGroup('group-pinned', true); }
  const box = document.getElementById('sidebarSearch');
  const q = box ? box.value : '';
  renderSidebar();
  if (q) filterSidebar(q);
}
function csSavedGroups() {
  try { const o = JSON.parse(localStorage.getItem('crm_nav_groups') || '{}'); return (o && typeof o === 'object') ? o : {}; }
  catch (e) { return {}; }
}
function csSaveGroup(gid, open) {
  const o = csSavedGroups();
  o[gid] = !!open;
  try { localStorage.setItem('crm_nav_groups', JSON.stringify(o)); } catch (e) {}
}
// The group that actually holds this screen — the Pinned group does not count, or a pinned screen
// would leave its own group shut for ever.
function csGroupOfTab(tabId) {
  const sel = '#sidebarNav .nav-group-items:not(#group-pinned) .nav-item[data-tab="' + tabId + '"]';
  const el = document.querySelector(sel);
  const g = el ? el.closest('.nav-group-items') : null;
  return g ? g.id : '';
}

function renderSidebar() {
  const nav = document.getElementById('sidebarNav');
  let h = '';
  function item(it, indent) {
    if (it.roles && (!STATE.user || it.roles.indexOf(STATE.user.role) < 0)) return;
    if (it.agencyOnly && !(STATE.user && STATE.user.is_agency === true)) return;
    const isGroup = it.type === 'group';
    if (isGroup) {
      const gid = 'group-'+it.label.toLowerCase().replace(/[^a-z]/g,'');
      h += `<button type="button" class="nav-item" onclick="toggleGroup('${gid}')" data-group="${gid}" aria-label="${it.label}">
        <span class="nav-icon">${it.icon}</span>
        <span class="nav-text" title="${it.label}">${it.label}</span>
        <span class="nav-arrow">▶</span>
      </button>`;
      h += `<div class="nav-group-items" id="${gid}">`;
      it.children.forEach(c => item(c, true));
      h += '</div>';
    } else {
      // A PLAN THE WORKSPACE DOES NOT OWN IS NAMED, NOT DISCOVERED BY A 402 (2026-12-03): the
      // badge comes from GET /billing/entitlements, which resolves the same module registry the
      // gate itself uses; when no read happened the map is empty and no badge is painted.
      const lockedName = (STATE.planLocked && STATE.planLocked[it.id]) || '';
      // THE STAR: pins this screen to the Pinned group at the top. It is a span with a role, not a
      // <button>, because a button inside a button is invalid and browsers swallow the inner click.
      const ps = csPins();
      const pinned = ps.indexOf(it.id) >= 0;
      const star = `<span class="nav-star${pinned ? ' pinned' : ''}" role="button" tabindex="-1" aria-label="${pinned ? 'Unpin' : 'Pin'} ${it.label}" aria-pressed="${pinned}" title="${pinned ? 'Unpin from the top' : 'Pin to the top'}" style="margin-left:auto;flex:none;font-size:.85rem;line-height:1;opacity:${pinned ? 1 : .5};cursor:pointer" onclick="csTogglePin('${it.id}', event)">${pinned ? '\u2605' : '\u2606'}</span>`;
      h += `<button type="button" class="nav-item${STATE.activeTab===it.id?' active':''}" onclick="switchTab('${it.id}')" data-tab="${it.id}" aria-label="${it.label}">
        <span class="nav-icon">${it.icon}</span>
        <span class="nav-text" title="${it.label}">${it.label}</span>${it.id === 'tasks' ? '<span id="navFollowupCount" class="nav-count" style="margin-left:auto;font-size:.66rem;font-weight:700;line-height:1.4;padding:0 6px;border-radius:9px;color:#fff;background:#dc2626;flex:none;display:none" title="Open follow-ups"></span>' : ''}${lockedName ? `<span class="nav-plan" style="margin-left:auto;font-size:.66rem;font-weight:700;letter-spacing:.03em;padding:1px 6px;border-radius:9px;color:#c2a14a;background:rgba(194,161,74,.14);border:1px solid rgba(194,161,74,.35);flex:none" title="${lockedName} is not included in your ${STATE.planName || 'current'} plan">Upgrade</span>` : ''}${star}
      </button>`;
    }
  }
  // THE PINNED GROUP sits above everything, and only exists once at least one screen is starred.
  {
    const pins = csPins().filter(id => !!NAV_BY_ID[id]);
    if (pins.length) {
      h += `<button type="button" class="nav-item" onclick="toggleGroup('group-pinned')" data-group="group-pinned" aria-label="Pinned">
        <span class="nav-icon">\u2b50</span>
        <span class="nav-text">Pinned</span>
        <span class="nav-arrow">\u25b6</span>
      </button><div class="nav-group-items" id="group-pinned">`;
      pins.forEach(id => item(NAV_BY_ID[id], true));
      h += '</div>';
    }
  }
  MENU.forEach(it => item(it, false));
  // SETTINGS IS A GROUP LIKE THE OTHERS (David, 2026-12-29): Profile, Billing & Plans, AI, the
  // Integration Center, Data mapping, Team & Invites, Webhooks, Branding, Business Profile and Mail
  // compliance used to sit under a bare divider, always open. They now collapse under "Settings",
  // shut unless it is the group holding the page you are on — the same rule as the other eight.
  // No screen was renamed or removed. The ADMIN block below (platform operators only) stays apart.
  h += `<button type="button" class="nav-item" onclick="toggleGroup('group-settings')" data-group="group-settings" aria-label="Settings">
    <span class="nav-icon">🛠️</span>
    <span class="nav-text" title="Settings">Settings</span>
    <span class="nav-arrow">▶</span>
  </button><div class="nav-group-items" id="group-settings">`;
  SETTINGS_MENU.forEach(it => item(it, true));
  h += '</div>';
  // The SERVER decides platform authority from users.is_platform_admin, resolved from the
  // DATABASE by the token subject (src/auth/platform_admin.rs) — every /api/admin/* route 403s
  // for anyone else. The role string is not authority: 'owner'/'admin' are TENANT vocabularies
  // (every real tenant user is 'owner'), so including them exposed the whole platform menu
  // (Features & Plans, Site Configuration, Telnyx/Email admin, Billing, Users) to customers.
  // The nav must follow the SERVER's answer, or the two disagree after the first grant/revoke:
  // invisible menu for a freshly-granted operator, or a menu whose every page 403s after a
  // revoke. Keep tenant-visible items in MENU or SETTINGS_MENU instead.
  const PLATFORM_ROLES = ['agency_admin', 'platform_admin', 'superadmin'];
  // `platform_admin` rides in the auth payload (data.team_member -> STATE.user). An ABSENT
  // field means UNKNOWN — a session stored in localStorage before this field shipped — and only
  // then is the old role list consulted, so an already-signed-in operator keeps their menu.
  const isPlatform = STATE.user && (STATE.user.platform_admin === undefined
    ? PLATFORM_ROLES.indexOf(STATE.user.role) >= 0
    : STATE.user.platform_admin === true);
  if (isPlatform) {
    h += '<div class="nav-divider">── ADMIN ──</div>';
    ADMIN_MENU.forEach(it => item(it, false));
  }
  // MCP is the LAST entry in the menu for every signed-in user, customer or operator alike.
  BOTTOM_MENU.forEach(it => item(it, false));
  nav.innerHTML = h;

  // Restore expanded groups
  // WHICH GROUPS ARE OPEN: the group holding the page you are on, plus any group you opened
  // yourself (remembered in this browser). Everything else starts closed, so the sidebar is six
  // lines instead of forty.
  const saved = csSavedGroups();
  const activeGroup = csGroupOfTab(STATE.activeTab);
  document.querySelectorAll('.nav-group-items').forEach(g => {
    const open = Object.prototype.hasOwnProperty.call(saved, g.id)
      ? !!saved[g.id]
      : (g.id === activeGroup);
    g.classList.toggle('expanded', open);
    const btn = document.querySelector('[data-group="' + g.id + '"]');
    if (btn) btn.classList.toggle('group-expanded', open);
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

// THE PHONE MENU (David, 2026-12-29): on a phone the sidebar is off-canvas — this opens it over the
// page with every group and label readable, and closes it again when a screen is chosen or the
// scrim is tapped. A no-op on a desktop, where the sidebar never moves.
function csPhoneMenu(open) {
  const sb = document.getElementById('sidebar');
  const sc = document.getElementById('navScrim');
  const btn = document.getElementById('menuToggle');
  if (!sb) return;
  const on = (open === undefined) ? !sb.classList.contains('phone-open') : !!open;
  sb.classList.toggle('phone-open', on);
  // The floating Support bubble and the Guide pill sit above everything (z-index 99999) and would
  // paint on top of the open menu; the body class hides them while the menu is up and brings them
  // back the moment it closes.
  document.body.classList.toggle('phone-menu-open', on);
  if (sc) sc.classList.toggle('show', on);
  if (btn) btn.setAttribute('aria-expanded', on ? 'true' : 'false');
}

function toggleGroup(gid) {
  const items = document.getElementById(gid);
  const btn = document.querySelector(`[data-group="${gid}"]`);
  if (!items) return;
  const isExpanded = items.classList.toggle('expanded');
  if (btn) btn.classList.toggle('group-expanded', isExpanded);
  if (!STATE.expandedGroups) STATE.expandedGroups = {};
  STATE.expandedGroups[gid] = isExpanded;
  csSaveGroup(gid, isExpanded);   // remembered next time this browser opens the console
}

function switchTab(tabId) {
  // The old standalone Analytics line is gone (CARD 20): its deep link opens the analytics home,
  // which IS the dashboard.
  if (tabId === 'analytics') tabId = 'dashboard';
  // The seven content screens are tabs of the Library module now (David, 2026-12-15): an old
  // sidebar id, shortcut, bookmark or link that names one opens Library on that tab instead of
  // landing on a dead id.
  if (typeof libraryLegacyAlias === 'function') {
    var libTab = libraryLegacyAlias(tabId);
    if (libTab) { STATE.libraryTab = libTab; tabId = 'library'; }
  }
  STATE.activeTab = tabId;
  // Opening a screen whose group is shut opens that group (and that choice is remembered like any
  // other), so the sidebar never hides the page you are looking at.
  if (typeof csGroupOfTab === 'function') {
    const gid = csGroupOfTab(tabId);
    if (gid) {
      const g = document.getElementById(gid);
      if (g && !g.classList.contains('expanded')) {
        g.classList.add('expanded');
        const b = document.querySelector('[data-group="' + gid + '"]');
        if (b) b.classList.add('group-expanded');
        csSaveGroup(gid, true);
      }
    }
  }
  const tabLabel = getTabLabel(tabId);
  document.getElementById('pageTitle').textContent = tabLabel;
  document.title = tabLabel + ' · CoreSwift CRM';
  // Update sidebar active
  document.querySelectorAll('.nav-item[data-tab]').forEach(el => {
    el.classList.toggle('active', el.dataset.tab === tabId);
  });
  if (window.innerWidth <= 768 && typeof csPhoneMenu === 'function') csPhoneMenu(false);
  renderTab(tabId);
  // Keep the address bar on the screen that is open, so a reload and a copied link both come back
  // HERE. replaceState, not pushState: a screen switch is not a new history entry, so Back keeps its
  // meaning. Measured 2026-12-08: a reload of Accounts landed on Dashboard and the URL named no
  // screen, so no operator screen could be linked at all.
  try {
    const q = new URLSearchParams(window.location.search);
    if (tabId && tabId !== 'dashboard') q.set('tab', tabId); else q.delete('tab');
    const qs = q.toString();
    history.replaceState(null, '', window.location.pathname + (qs ? '?' + qs : '') + (window.location.hash || ''));
  } catch (_) { /* an address-bar update must never break a screen switch */ }
  // Tell the inline guide which console screen is now open. The tab switch changes no path and no
  // hash, so the widget cannot follow it on its own — it needs this forced key (fleet standard).
  // Inside the Library module the guide follows the open TAB, not just the module frame.
  if (window.inlineGuidePage) window.inlineGuidePage((tabId === 'library' && typeof libraryGuideKey === 'function') ? libraryGuideKey() : tabId);
  // Close user menu
  document.getElementById('userMenu').classList.remove('show');
}


// The setup card's three controls. Delegated, because the card is rebuilt on every Dashboard visit and
// because an inline onclick carrying a server-supplied string is how this console has been broken.
document.addEventListener('click', function (ev) {
  const t = ev.target;
  if (!t || !t.closest) return;
  const go = t.closest('[data-setup-go]');
  if (go) { ev.preventDefault(); switchTab(go.getAttribute('data-setup-go')); return; }
  if (t.closest('[data-setup-hide]')) {
    ev.preventDefault();
    localStorage.setItem('crm_setup_hidden', '1');
    switchTab('dashboard');
    return;
  }
  if (t.closest('[data-setup-show]')) {
    ev.preventDefault();
    localStorage.removeItem('crm_setup_hidden');
    switchTab('dashboard');
  }
});

function getTabLabel(id) {
  const all = [...MENU, ...SETTINGS_MENU, ...ADMIN_MENU, ...BOTTOM_MENU];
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
    // SOURCE OF TRUTH for "this account's plan": GET /api/billing/subscription answers the tenant's
    // OWN tenant_plans row and its plan_id IS the plan the account is on; a tenant with no row gets
    // the route's own declared default (default_plan = the Free row). The display NAME is then read BY
    // ID from GET /api/billing/plans/:id — never by position, never hardcoded. This replaces
    // plans.find(p => p.is_current || p.is_default) || plans[0], which fell back to plans[0] because no
    // plan carries is_current/is_default — every paid account was told it was on Free and upsold.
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
    // The account chip's LEVEL badge: the REAL plan name, or nothing. Never a literal.
    const badge = document.getElementById('userPlanBadge');
    if (badge) { badge.textContent = STATE.planName; badge.style.display = STATE.planName ? '' : 'none'; }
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
  // ── WHICH PANELS THIS PLAN DOES NOT INCLUDE (measured 2026-12-03) ─────────────────────────────
  // The gate that refuses a pane resolves through the module registry, so this read is the one
  // source that cannot disagree with the 402 the pane itself answers. Keys -> the tab ids they own;
  // a denied key with no screen (affiliates) simply paints nothing. Fail-silent: without a read the
  // sidebar shows no badge, never a guess.
  const PLAN_LOCK_TABS = {
    account_match: ['duplicates'],
    // lead-scoring left this list (lead-scoring spec, 2026-12-28): every account scores its
    // contacts, so the screen is never locked behind a plan.
    ai_enabled: ['ai-assistant', 'ai-settings'],
    // NOT 'rules' any more (David, 2026-12-04): the Rules screen is reachable on EVERY plan because
    // the default follow-up cadence lives on it and runs from day one. A "Upgrade" badge on a screen
    // whose first card says "already running" teaches the customer the cadence is locked too. The
    // rule BUILDER inside the screen keeps its own gate and states it in place.
    automation: [],
    client_portal: ['client-portal'],
    helpdesk: ['knowledge'],
    notifications: ['notifications'],
    round_robin: ['round-robin'],
    training: ['training'],
    tickets: ['tickets', 'ticket-routing'],
    webhooks: ['webhooks']
  };
  try {
    const ent = await API.get('/billing/entitlements');
    const locked = {};
    if (ent && Array.isArray(ent.denied)) {
      ent.denied.forEach(function (d) {
        const key = d && d.key;
        (PLAN_LOCK_TABS[key] || []).forEach(function (tab) {
          locked[tab] = (d && d.name) || key;
        });
      });
    }
    STATE.planLocked = locked;
    if (typeof renderSidebar === 'function') renderSidebar();
    // renderSidebar rebuilds the nav, so the follow-up count has to be repainted with it.
    if (typeof refreshFollowupBadge === 'function') refreshFollowupBadge();
    // The pane may already be open (a reload lands on the saved tab): repaint it through the same
    // gate the click would now take, so a Free account never sits on a live screen of dead controls.
    if (STATE.activeTab && locked[STATE.activeTab] && !PLAN_LOCK_OWN_GATE[STATE.activeTab] && TAB_RENDERERS[STATE.activeTab]) {
      renderTab(STATE.activeTab);
    }
  } catch (e2) {
    // No read, no badge. The pane's own 402 sentence still explains the gate to whoever lands on it.
  }
}

// ── THE NAV COUNT: work waiting is visible from EVERY screen ───────────────────────────────────
// The default cadence files follow-up tasks on its own, and until now a task announced itself only
// after the customer opened the Tasks tab. This reads the SAME count that screen reads
// (GET /tasks?status=open&limit=1 answers open_count) and paints it beside the Tasks entry. It is
// deliberately silent on any failure — a plan gate or an outage must not leave a stale number in the
// nav — and it never invents a zero: no response, no badge.
async function refreshFollowupBadge() {
  const el = document.getElementById('navFollowupCount');
  if (!el) return;
  let r = null;
  try { r = await API.get('/tasks?status=open&limit=1'); }
  catch (e) { el.textContent = ''; el.style.display = 'none'; return; }
  const still = document.getElementById('navFollowupCount');
  if (still !== el) return;                    // the nav was rebuilt while we waited
  const n = (r && typeof r.open_count === 'number') ? r.open_count : null;
  if (n === null) { el.textContent = ''; el.style.display = 'none'; return; }
  if (n > 0) {
    el.textContent = n > 99 ? '99+' : String(n);
    el.title = n === 1 ? '1 open follow-up' : n + ' open follow-ups';
    el.style.display = '';
  } else { el.textContent = ''; el.style.display = 'none'; }
}

function showUpgradeBanner() {
  // kanban cron 2026-10-31: a dismissal is the USER's answer and it must outrank the upsell.
  // Every plan-gated call answers 402 and the 402 path calls this function, and a Free account
  // fires six gated calls on load — so removing the class unconditionally re-showed the banner on
  // every reload even though dismissBanner() had written `crm_banner_dismissed`. Respect the flag;
  // the gated pane's own lock card still explains the gate to whoever lands on it.
  if (localStorage.getItem('crm_banner_dismissed')) return;
  document.getElementById('upgradeBanner').classList.remove('dismissed');
}

function dismissBanner() {
  document.getElementById('upgradeBanner').classList.add('dismissed');
  localStorage.setItem('crm_banner_dismissed', '1');
}
async function requestPlanChange(idx, btn) {
  const p = (window.__csUpgradePlans || [])[idx];
  if (!p || !btn || btn.disabled) return;
  const user = STATE.user || {};
  if (!user.account_id) { toast('Please sign in again to send a plan request', 'error'); return; }
  // MONTHLY OR YEARLY (2026-12-03). Every paid card advertises its annual price ("or $290/yr —
  // two months free"), and while card payment is off the ONLY door is this request, which recorded
  // no interval at all: a customer asking at the annual price was indistinguishable from one asking
  // monthly, and the operator seeded (and would bill) the monthly tier. The pressed button names
  // the price that was meant, and the note carries it onto the queue row in the operator's own words.
  const wantYearly = !!(btn && btn.getAttribute('data-pay-interval') === 'year');
  const yearlyPrice = Math.round(Number(p.price_yearly) || 0);
  const name = (p.name || p.slug || 'this') + (wantYearly && yearlyPrice ? ' (yearly, $' + yearlyPrice + '/yr)' : '');
  const price = p.price_monthly || p.price || 0;
  btn.disabled = true;
  btn.textContent = 'Sending…';
  try {
    // THE SIGNED-IN DOOR (kanban t_42872c18). This button used to post to the ANONYMOUS public
    // support intake, which wrote a tenantless ticket whose only marker was its subject prose — so
    // the operator's cross-tenant plan queue could not show it as a plan request and nothing on the
    // row recorded WHICH plan was picked. POST /api/v1/plan-requests files the ask against the
    // CALLER'S account, with the plan's slug, after the server checks the slug against the
    // catalogue; it answers {status:'filed'|'existing', id, plan_slug, notified} and the row is
    // committed BEFORE the operator is mailed.
    const onInbox = String(STATE.planName || '').toLowerCase() === 'inbox';
    const d = await API.call('POST', '/v1/plan-requests', {
      plan_slug: p.slug || '',
      // WHICH PRICE (migration 262): the pressed button says it, and the server records it as data
      // so the operator's seat step bills the interval the customer actually chose.
      billing_cycle: wantYearly ? 'yearly' : 'monthly',
      note: 'Asked from Plans & Billing while on ' + (STATE.planName || 'no plan') + ' today.'
        + (wantYearly
          ? ' REQUESTED AT THE YEARLY PRICE: $' + yearlyPrice + ' a year, one charge for twelve months'
            + (price ? ' (not $' + price + ' a month)' : '') + '.'
          : '')
        + (onInbox
          ? ' IMPORTANT: this upgrade must cancel the $1 Inbox subscription in the same step — the '
            + 'account must never be billed $1 on top of the new plan.'
          : '')
        + ' Account: ' + (user.account_name || user.company || '(unnamed)') + '.'
    });
    btn.textContent = '✓ Request sent';
    btn.disabled = true;
    const note = document.querySelector('[data-plan-request-note]');
    if (note) {
      note.style.display = 'block';
      // THE PROMISE IS THE SERVER'S TO MAKE (2026-11-25). This screen used to answer the same
      // sentence whatever happened — "CoreSwift has been notified … and will email you" — while the
      // intake withholds the operator alert whenever sending is stopped (EMAIL_SENDING_PAUSED), when
      // the request comes from the operator's own account, or from a test identity. The row is
      // always in the queue; only the mail differs, so the copy branches on `notified`.
      const notified = d && d.notified === true;
      // A REPEAT PRESS IS NOT A NEW REQUEST (2026-11-25). The intake answers status:'existing'
      // for the same address and subject while a ticket is still open, and that arm attempts no
      // alert at all — so `notified` is simply absent, and the old copy told a customer who had
      // pressed Upgrade twice that no notification email went out, about a request already in
      // the queue. `status` is read first because it decides what the sentence is about.
      const already_filed = String((d && d.status) || '') === 'existing';
      note.textContent = already_filed
        ? 'Already with our team — this account’s request for the ' + name
          + ' plan was filed earlier and is in CoreSwift’s queue, so there is nothing'
          + ' more to send. Nothing was charged.'
        : notified
        ? 'Request sent — CoreSwift has been notified and will review this account'
          + ' for the ' + name + ' plan and email you. Nothing was charged.'
        : 'Request sent — it is in CoreSwift’s queue for the ' + name + ' plan, and the team reads'
          + ' it there. No notification email went out for this request, so nothing is waiting in'
          + ' your inbox. Nothing was charged.';
    }
  } catch (e) {
    btn.disabled = false;
    btn.textContent = 'Request this plan';
    toast('The request could not be sent: ' + e.message, 'error');
  }
}


// A hosted payment page a buyer can actually be SENT to. A URL-syntax test alone is not enough:
// the fleet's probe/reserved hosts (`*.invalid`, `*.test`, `*.example`, localhost, test.com, x.com)
// are exactly what a leftover probe row points at, and `https://example.invalid/probe-pay-...`
// passes every syntax check while resolving to nothing. MEASURED 2026-11-17: the live `starter`
// plan carried such a link, so it counted as a payable plan and a buyer who pressed "Open payment
// page" landed on a host that does not resolve. Server-verified `dead` verdicts are the other half
// (`/billing/readiness` on the admin console); this helper refuses what a link obviously is not.
// THE CARD DOOR (kanban t_da0e10b9, completed 2026-12-07). The modal has offered a "Pay by card"
// / "Pay yearly" button since the till was built, bound to `payByCard` — and that function was
// never written, so the press threw `ReferenceError: payByCard is not defined` and NOTHING happened:
// no request, no sentence, a dead money button on every install that configures a processor. This is
// the missing half. It mints a real provider session for THIS plan (`POST /billing/checkout/session`
// prices the plan row itself — never this page) and sends the buyer to the processor's own page; the
// plan is seated by the processor's SIGNED WEBHOOK, not by the return URL. Every refusal (no
// processor, plan off sale, $0 plan) is painted in the CARD'S OWN note, verbatim, and the button is
// left usable beside it so the buyer can fall back to "Request this plan". Nothing is charged here.
async function payByCard(idx, btn) {
  const plans = window.__csUpgradePlans || [];
  const p = plans[idx];
  if (!p) return;
  // WHICH RAIL (David, 2026-12-11): the button pressed says it. Never a remembered preference, and
  // never a default that quietly picks PayPal.
  const rail = (btn && btn.getAttribute('data-pay-rail') === 'paypal') ? 'paypal' : 'card';
  const note = document.querySelector('[data-pay-note="' + idx + '"]');
  const wantYearly = !!(btn && btn.getAttribute('data-pay-interval') === 'year');
  const interval = wantYearly ? 'yearly' : 'monthly';
  const original = btn ? btn.textContent : '';
  const say = (msg) => {
    if (note) { note.textContent = msg; note.style.display = 'block'; }
    if (btn) { btn.disabled = false; btn.textContent = original; }
  };
  if (btn) { btn.disabled = true; btn.textContent = 'Opening secure checkout…'; }
  if (note) { note.style.display = 'none'; note.textContent = ''; }
  try {
    const d = await API.call('POST', '/billing/checkout/session',
      { plan_slug: p.slug || '', interval: interval, rail: rail });
    const url = d && typeof d.url === 'string' ? d.url.trim() : '';
    if (!url) { say('The checkout did not return a payment page, so nothing was charged. Press "Request this plan" and our team will take it from here.'); return; }
    // The provider's own page. A redirect that the browser refuses (a bad URL) must never leave the
    // buyer staring at a disabled button, so the failure arm says what happened and re-arms it.
    try { window.location.href = url; }
    catch (_) { say('Could not open the secure checkout page. Press "Request this plan" and our team will take it from here.'); }
  } catch (e) {
    say(e && e.message ? e.message : 'The secure checkout could not be started, so nothing was charged.');
  }
}

async function openUpgradeModal() {
  let plansHtml = '<div class="loading-wrap"><div class="spinner"></div> Loading plans...</div>';
  showModal('Compare Plans', plansHtml, '', true);
  try {
    // same envelope: without the unwrap `plans.forEach` did not exist and the modal could not list a
    // single plan (it painted an error instead of "No plans available")
    const plansRes = await API.get('/billing/plans');
    const plans = famList(plansRes, 'plans');
    // CARD RAIL (kanban t_da0e10b9). The server says whether THIS install can mint a card
    // checkout straight from the plan row. True means every active paid tier can be paid for by
    // card without the operator pasting a hosted link anywhere, so the card door is offered.
    const cardCheckout = !!(plansRes && plansRes.card_checkout);
    // Two rails, two switches (David, 2026-12-11). `rails` says which can take money right now; the
    // prices arrive in cents, so this file never computes a price.
    const rails = (plansRes && plansRes.rails) || {};
    const cardRail = !!(rails.card && rails.card.available) || cardCheckout;
    const paypalRail = !!(rails.paypal && rails.paypal.available);
    const discountCopy = (plansRes && plansRes.discount_copy) || '5% off when you pay by card';
    const cents = (c) => { const n = Number(c); return isFinite(n) ? '$' + (n / 100).toFixed(2) : '$0.00'; };
    // The Inbox door ($1/mo, $10/yr): a STANDALONE plan, not a rung of the CRM ladder. It ships
    // inactive until a payment page exists, so `GET /plans` (active only) never returns it — the
    // console still has to SHOW it, with its own annual price and a request path, or the receive-only
    // banner's "Keep inbox — $1/mo" would lead nowhere. Best-effort: if the read fails the modal
    // simply lists the active plans.
    try {
      const inbox = await API.get('/billing/plans/slug/inbox');
      const inboxPlan = inbox && (inbox.plan || inbox);
      if (inboxPlan && inboxPlan.id && !plans.some(x => String(x.id) === String(inboxPlan.id))) {
        plans.splice(Math.min(1, plans.length), 0, inboxPlan);
      }
    } catch (e) { /* the active ladder still renders */ }
    if (plans.length === 0) {
      document.querySelector('#modalContainer .modal-body').innerHTML = '<p class="empty-state">No plans available</p>';
      return;
    }
    plansHtml = '<div class="plans-grid">';
    plans.forEach((p, i) => {
      // the account's OWN plan row decides the badge (STATE.planId from checkPlan); a name match can
      // badge two rows, and the plans[0] fallback badged Free for every tenant
      const isCurrent = String(p.id) === String(STATE.planId);
      const price = p.price_monthly || p.price || 0;
      // The Inbox door is priced as a standalone door: monthly first, then the annual saving, and it
      // must never be described as free (brief §5).
      const isInbox = String(p.slug || '') === 'inbox';
      const features = isInbox
        ? ['One private inbox on your own domain', 'Send and receive with your own Mailgun account',
           'Mailbox only — no CRM, calendar or campaigns']
        : planFeatureList(p.features);
      // THE ANNUAL PRICE IS OFFERED ON EVERY TIER (2026-11-29). `plans.price_yearly` is set on
      // every active rung (starter 290, professional 790, enterprise 1190, agency 1490 — two months
      // free on each) and `POST /api/billing/checkout/session` already mints a yearly session, but
      // this modal printed the annual figure only for the standalone Inbox door and always asked the
      // server for `month`. A customer could therefore never buy the yearly plan the catalogue prices.
      const yearly = Math.round(Number(p.price_yearly) || 0);
      // A $0 TIER IS NOT A PURCHASE (2026-12-03). Every non-current card carried "Request this
      // plan", so a paid account's Free card offered an action the server refuses — a buy screen
      // with a button that cannot work. Free is included with every account (Cancel subscription is
      // the door back to it), so a $0 card says that instead of asking.
      const priced = (Number(p.price_monthly) || 0) > 0 || yearly > 0;
      // THE TWO NUMBERS, SIDE BY SIDE (David, 2026-12-11): the card price (list − 5%) and the list
      // price PayPal pays, both printed before any payment page opens.
      const pr = (p.pricing && typeof p.pricing === 'object') ? p.pricing : {};
      const mPr = pr.monthly || null;
      const yPr = pr.yearly || null;
      const monthCard = mPr ? Number(mPr.card_cents) || 0 : Math.round(price * 100);
      const monthList = mPr ? Number(mPr.list_cents) || monthCard : monthCard;
      const yearCard = yPr ? Number(yPr.card_cents) || 0 : (yearly > 0 ? yearly * 100 : 0);
      const yearList = yPr ? Number(yPr.list_cents) || yearCard : yearCard;
      const priceLine = isInbox
        ? `${price}<span>/mo</span><div style="font-size:12px;opacity:.75;margin-top:2px">$${p.price_yearly || 10}/yr — two months free</div>`
        : `${cents(monthCard)}<span>/mo by card</span>`
            + `<div style="font-size:12px;opacity:.75;margin-top:2px">list ${cents(monthList)} — ${escapeHtml(discountCopy)} · ${cents(monthList)}/mo with PayPal</div>`
            + (yearly > 0
              ? `<div style="font-size:12px;opacity:.75;margin-top:2px">or ${cents(yearCard)}/yr by card — list ${cents(yearList)}</div>`
              : '');
      plansHtml += `<div class="plan-card${isCurrent?' current':''}">
        ${isCurrent ? '<span class="badge badge-primary plan-badge">Current</span>' : ''}
        <div class="plan-name">${escapeHtml(p.name)}</div>
        <div class="plan-price">$${priceLine}</div>
        <ul class="plan-features">
          ${features.map(f => `<li class="check">✓ ${escapeHtml(f)}</li>`).join('')}
        </ul>
        ${isCurrent ? '' : (!priced
          ? `<div class="form-hint" style="margin-top:10px">Included with every account — <strong>Cancel subscription</strong> returns a paid account here.</div>`
          : `<button class="btn btn-primary btn-sm" data-request-plan="${i}" style="margin-top:10px">Request this plan</button>`
            + (yearly > 0
              ? `<button class="btn btn-secondary btn-sm" data-request-plan="${i}" data-pay-interval="year" style="margin-top:8px;display:inline-block">Request yearly — $${yearly}/yr</button>`
              : ''))}
        ${(!isCurrent && p.is_active !== false && priced && (cardRail || paypalRail))
          ? `<div style="margin-top:8px">`
            + (cardRail ? `<button class="btn btn-primary btn-sm" data-card-pay="${i}" data-pay-rail="card">Credit card — ${cents(monthCard)}/mo</button>` : '')
            + (paypalRail ? ` <button class="btn btn-secondary btn-sm" data-card-pay="${i}" data-pay-rail="paypal">PayPal — ${cents(monthList)}/mo</button>` : '')
            + `</div>`
            + (yearCard > 0
              ? `<div style="margin-top:6px">`
                + (cardRail ? `<button class="btn btn-ghost btn-sm" data-card-pay="${i}" data-pay-rail="card" data-pay-interval="year">Credit card — ${cents(yearCard)}/yr</button>` : '')
                + (paypalRail ? ` <button class="btn btn-ghost btn-sm" data-card-pay="${i}" data-pay-rail="paypal" data-pay-interval="year">PayPal — ${cents(yearList)}/yr</button>` : '')
                + `</div>`
              : '')
          : ''}
        <div data-pay-note="${i}" style="display:none;font-size:12px;color:var(--text-secondary);margin-top:6px"></div>
        ${(!isCurrent && p.is_active === false)
          ? `<div data-plan-not-on-sale="1" style="font-size:12px;opacity:.8;margin-top:8px">Sales are not open for this plan yet — pressing Request reaches our team, and nothing is charged.</div>`
          : ''}
      </div>`;
    });
    plansHtml += '</div>';
    // No press on a non-current card: checkout and both provider webhooks are retired (t_0fe500d4)
    // and the plan writers are operator-only -- POST/PATCH /api/billing/subscription answers 403 for
    // every tenant token (t_8d91f70c) -- so a per-plan press could never complete a change. It used
    // to render with no handler at all (kanban t_fa43f3e8). The comparison is informational and
    // CoreSwift assigns the plan to the account (PUT /api/admin/tenants/:id/plan).
    // 2026-11-08: a plan the operator has given a hosted payment page (`plans.checkout_url`) ALSO
    // shows that page as a second door. Nothing about it runs on this installation -- the buyer pays
    // on the operator's own page and the account is switched on by hand -- which is exactly why the
    // request button stays first and stays wired. If the page does not open, the request still works.
    // THE STANDALONE $1 RULE (kanban t_5d1d6d31). An account on Inbox that upgrades must be told
    // the $1 ENDS in the same step — never $30, no stacked subscriptions, no proration surprise.
    // The server enforces it (one open plan line, closed by the plan write itself); this sentence
    // is how the customer knows it BEFORE pressing anything.
    var onInbox = plans.some(function (p) {
      return String(p.slug || '').toLowerCase() === 'inbox' && String(p.id) === String(STATE.planId);
    });
    if (onInbox) {
      plansHtml += '<p data-inbox-upgrade-note="1" style="color:var(--text-secondary);font-size:13px;'
        + 'margin-top:14px;text-align:center;border:1px solid rgba(128,128,128,.3);border-radius:8px;padding:10px">'
        + '<strong>Upgrading cancels your Inbox subscription in the same step.</strong> You pay only the '
        + 'new plan’s price — never $1 on top of it — and the new period starts today, so there is no '
        + 'proration. Moving back down to Inbox returns you to $1, and your mailbox and all its mail stay '
        + 'exactly where they are.</p>';
    }
    // ONE LIVE DOOR (kanban t_d1a19cf8). The pasted hosted page is retired — its control, its save
    // handler and its helper are gone from this file: a plan charges on ITS OWN processor, and the
    // account is switched on when that processor's signed webhook confirms the payment.
    var cardDoor = cardCheckout && plans.some(function (p) {
      return String(p.id) !== String(STATE.planId) && p.is_active !== false
        && ((Number(p.price_monthly) || 0) > 0 || (Number(p.price_yearly) || 0) > 0);
    });
    plansHtml += '<p style="color:var(--text-secondary);font-size:13px;margin-top:14px;text-align:center">'
      + (cardDoor || paypalRail
        ? 'Pay by card and you pay the lower price — ' + escapeHtml(discountCopy) + '. PayPal pays the list price. Both prices are shown before you pay, both pages are secure, and your account is switched onto the plan once the payment lands. Prefer our team to do it? Press <strong>Request this plan</strong>.'
        : 'Plan changes are made by CoreSwift for your account. Press <strong>Request this plan</strong> \u2014 or <strong>Request yearly</strong> where the annual price is shown \u2014 and it reaches our team with the price you picked.')
      + '</p>';
    plansHtml += '<p id="planRequestNote" data-plan-request-note style="display:none;color:var(--success);font-size:13px;margin-top:8px;text-align:center"></p>';
    document.querySelector('#modalContainer .modal-body').innerHTML = plansHtml;
    // THE ASK IS NOT LOST WHEN THE MODAL CLOSES (2026-11-28). "Request this plan" wrote the row into
    // the operator's queue and then no screen ever showed it again: a buyer who came back a day later
    // could not tell whether their request had reached us, and pressing again just re-filed the same
    // ask. GET /api/v1/plan-requests now answers from the SESSION's own account (the server scopes
    // it on the claim, never on anything this page sends). A failed read paints nothing — a plan
    // screen must never turn a network blip into an error — and a closed request is shown as closed
    // rather than quietly dropped.
    fetch('/api/v1/plan-requests', { headers: { 'Authorization': 'Bearer ' + STATE.token } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (d) {
        var items = (d && Array.isArray(d.items)) ? d.items : [];
        var body = document.querySelector('#modalContainer .modal-body');
        if (!items.length || !body || body.querySelector('[data-my-plan-requests]')) return;
        var words = { open: 'with our team', contacted: 'we have been in touch', closed: 'closed' };
        var rows = items.slice(0, 3).map(function (it) {
          var when = it.created_at ? new Date(it.created_at).toLocaleDateString() : '';
          var name = it.plan_name || it.plan_slug || 'this plan';
          return '<li>' + escapeHtml(name) + ' — ' + escapeHtml(words[it.state] || 'with our team')
            + (when ? ' (asked ' + escapeHtml(when) + ')' : '') + '</li>';
        }).join('');
        var box = document.createElement('div');
        box.setAttribute('data-my-plan-requests', '1');
        box.style.cssText = 'margin:0 0 14px;padding:12px 14px;border:1px solid rgba(128,128,128,.35);'
          + 'border-left:4px solid #2563eb;border-radius:8px;text-align:left;font-size:13px';
        box.innerHTML = '<div style="font-weight:700;margin-bottom:6px">Your plan requests</div>'
          + '<ul style="margin:0;padding-left:18px">' + rows + '</ul>';
        body.insertBefore(box, body.firstChild);
      })
      .catch(function () { /* the ladder below still works */ });
    // HOW TO PAY (kanban t_3f4c16a7). This installation has no card till, so a buyer who asks for a
    // paid plan is told a person will switch the account on — and nothing ever said WHERE the money
    // goes. The operator's own words are read from the ANONYMOUS price list (the same payload the
    // public pricing page reads), so one box in the admin console reaches every buyer. A failed read
    // shows nothing: a buy screen must never turn a network blip into an error, and empty = off.
    fetch('/api/v1/public/plans', { headers: { 'Accept': 'application/json' } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (d) {
        var words = (d && typeof d.payment_instructions === 'string') ? d.payment_instructions.trim() : '';
        var body = document.querySelector('#modalContainer .modal-body');
        if (!words || !body || body.querySelector('[data-how-to-pay]')) return;
        var box = document.createElement('div');
        box.setAttribute('data-how-to-pay', '1');
        box.style.cssText = 'margin-top:16px;padding:14px 16px;border:1px solid rgba(128,128,128,.35);border-left:4px solid #2563eb;border-radius:8px;text-align:left';
        var h = document.createElement('div');
        h.style.cssText = 'font-weight:700;margin-bottom:6px';
        h.textContent = 'How to pay for a paid plan';
        var para = document.createElement('p');
        para.style.cssText = 'margin:0;font-size:13px;white-space:pre-wrap;color:var(--text-secondary)';
        para.textContent = words;
        box.appendChild(h);
        box.appendChild(para);
        body.appendChild(box);
      })
      .catch(function () { /* the plan ladder above still works */ });
    // Wire the request buttons AFTER the markup exists (the pane is rebuilt on every open, so a
    // per-render listener cannot go stale). The plan list is kept on window because the handler is
    // called from an inline attribute-free listener and needs the row, not a name match.
    window.__csUpgradePlans = plans;
    document.querySelectorAll('#modalContainer [data-request-plan]').forEach(b => {
      b.addEventListener('click', () => requestPlanChange(Number(b.getAttribute('data-request-plan')), b));
    });
    // The card door: one press mints a real provider session for THIS plan and sends the buyer
    // to the provider's own page (the money never touches this app). A refusal is painted in the
    // card's own note, verbatim, and the Request button stays available beside it.
    document.querySelectorAll('#modalContainer [data-card-pay]').forEach(b => {
      b.addEventListener('click', () => payByCard(Number(b.getAttribute('data-card-pay')), b));
    });
  } catch(e) {
    document.querySelector('#modalContainer .modal-body').innerHTML = `<p style="color:var(--error)">Failed to load plans: ${escapeHtml(e.message)}</p>`;
  }
}

// ===== TAB RENDERING =====
// ── A PLAN THIS WORKSPACE DOES NOT OWN IS THE GATE, NOT A SCREEN OF DEAD CONTROLS (2026-12-05) ──
// The sidebar already names the limit ("Upgrade", from GET /billing/entitlements). Until now the
// live pane was still built underneath it, so a Free account was offered "Hand a lead to the
// team", "+ New Team", "+ Add Endpoint", an "Ask" box and a working-looking "Score destinations"
// form — every one of which can only answer 402/403, on a screen whose own sentence said the
// feature was not included. Those panes now paint the gate alone, with the feature the server
// named and one door to the price list. Five panes keep their own gate because their UN-gated
// first step is real work: the ticket list's intake note, the portal address step, writing help
// articles by hand, alert rules under Notifications, and Training (which names its lessons).
// 'dashboard' is the analytics home (CARD 20): ALWAYS ON, never gated behind a plan panel.
const PLAN_LOCK_OWN_GATE = { 'tickets': 1, 'client-portal': 1, 'knowledge': 1, 'notifications': 1, 'training': 1, 'dashboard': 1, 'my-widgets': 1 };
function planGatePanel(tabId) {
  const feature = (STATE.planLocked && STATE.planLocked[tabId]) || 'This screen';
  const plan = STATE.planName || 'current';
  const fe = escapeHtml(feature);
  return '<div class="card"><div class="card-body" data-plan-gate="' + escapeHtmlAttr(tabId) + '">' +
    '<p style="color:var(--text-secondary);margin:0">\u{1F512} ' + fe + ' is not included in your ' + escapeHtml(plan) +
    ' plan, so there is nothing to set up on this screen yet.</p>' +
    '<p style="font-size:13px;color:var(--text-secondary);margin:10px 0 0">Nothing this account already holds is lost — ' +
    'the screen fills in the moment a plan that includes ' + fe + ' is switched on.</p>' +
    '<div style="display:flex;gap:10px;align-items:center;margin-top:14px;flex-wrap:wrap">' +
    '<button type="button" class="btn btn-primary btn-sm" onclick="switchTab(\'billing\')">See plans</button>' +
    '<span style="font-size:13px;color:var(--text-secondary)">Every plan and its price are on the Billing screen, and a request from there reaches our team.</span>' +
    '</div></div></div>';
}
function renderTab(tabId) {
  const container = document.getElementById('tabPanels');
  const fn = TAB_RENDERERS[tabId];
  if (fn && STATE.planLocked && STATE.planLocked[tabId] && !PLAN_LOCK_OWN_GATE[tabId]) {
    container.innerHTML = planGatePanel(tabId);
    return;
  }
  if (fn) {
    container.innerHTML = fn();
    a11yBindLabels(container);
    // If there's an async loader, call it
    if (TAB_LOADERS[tabId]) {
      TAB_LOADERS[tabId]();
    }
    // CARD 20 — the thin strip of numbers at the top of every module page (its group tab one tap
    // away). Absent on the analytics home itself, and a no-op for a screen with no strip.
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

function pageHeader(title, desc, actions) {
  return `<div class="page-header">
    <h2>${title}</h2>
    ${desc ? `<p>${desc}</p>` : ''}
    ${actions ? `<div class="page-actions">${actions}</div>` : ''}
  </div>`;
}

function card(header, body, footer, elId) {
  return `<div class="card"${elId ? ` id="${elId}"` : ''}>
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
}

const TAB_RENDERERS = {};


/* A FAILED READ MUST SPEAK TO A CUSTOMER, NOT A DEVELOPER (2026-11-18). Eleven panels in this
   console printed "<Thing> endpoint: <raw error text>" — measured live copies of that pattern, e.g.
   "Contacts endpoint: HTTP 500" — which tells a business owner nothing they can act on and leaks
   our own vocabulary into the product. One sentence everywhere; it never claims data was lost,
   only that this read did not answer. */
function readFailed(what) {
  return 'We could not load ' + what + ' just now. Nothing was changed — reload the page to try again.';
}

function escapeHtmlAttr(str) {
  return String(str).replace(/&/g,'&amp;').replace(/"/g,'&quot;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
}

const TAB_LOADERS = {};

// A 402 from API.call is the PLAN GATE, not a failed load. The client collapses every 402 onto the
// sentinel message 'Payment required' (it fires the upgrade banner first) and carries the SERVER's
// own sentence on err.planMessage — so a panel that prints e.message raw shows the customer the
// internal words instead of naming the limit. This returns the sentence to show. The sentinel itself
// is deliberately left intact: the AI panel (loadAiTab) and the Tracked Links panel still test it.
function planGateText(e){
  if (e && e.planGate) return e.planMessage || 'This feature is not included in your current plan.';
  return String((e && e.message) || e);
}

// ========== TEAM & INVITES (POST /api/auth/invite, GET /api/auth/invites) ==========
// The API is the real gate: create_invite/list_invites answer 403 for any role other than
// owner/admin. canManageTeam() only decides whether the controls are rendered at all, so a
// member never sees a button that would dead-end on an error.
function canManageTeam() {
  // The SAME four account-admin roles the API's `is_account_admin` accepts. A literal
  // owner/admin pair here told an `agency_admin` (the platform operator) that the API
  // refused them, while the API had already been fixed to admit them — the screen and the
  // route must agree, or the sentence it renders is a lie.
  const r = STATE.user && STATE.user.role;
  return !!(r === 'owner' || r === 'account_owner' || r === 'admin' || r === 'agency_admin');
}

// Payment history (item 2 of t_05d1f961): measured, not assumed, on 2026-09-22.
// GET /billing/checkout/sessions stays DELETED — it read a `checkout_sessions` table that did not
// exist (guaranteed 500), and it was never re-registered. The whole checkout surface followed it on
// 2026-09-25 (t_0fe500d4): the checkout-create route, the four provider session helpers, the two
// public provider webhooks and migration 097 dropped the table.
//   - There is no payments/invoices table in this schema at all.
//   - `payment_webhook_events` (provider_type, event_type, event_id, raw_body, headers, status,
//     error_message, created_at) has NO tenant_id column — it is an ops record of inbound provider
//     events, so it cannot honestly be rendered as one tenant's payment history.
//   - The only tenant-scoped money ledger is `credit_transactions`, and it is already on this tab
//     (loadCredits() renders action / credits / description / date for the signed-in tenant).
// So payment history = the Credits ledger above; no new route was wired to a non-existent table.

// ={20,}
// WIRED FAMILIES — every family below was a registered, live backend block that no
// shipped surface called, sitting under a tab that was a placeholder or a fake.
// Each surface here renders real rows from the family's own endpoints and every
// control performs a real request (no toast-only buttons).
// Server counterpart repaired in the same change: src/pipelines/*, src/scoring/*,
// src/tags/*, src/integrations/*, src/automation/actions.rs.
// ============================================================================

function famList(res, key) {
  if (Array.isArray(res)) return res;
  if (res && Array.isArray(res[key])) return res[key];
  if (res && res.data && Array.isArray(res.data)) return res.data;
  return [];
}
function fh(v) { return escapeHtml(String(v === null || v === undefined || v === '' ? '—' : v)); }
function famErr(el, label, e) {
  // A 402 is the plan gate, not a failed load: name the limit (the SERVER's own sentence) instead
  // of printing the request's own words. Same treatment the Webhooks panel gives its 402.
  if (e && e.planGate) {
    el.innerHTML = card(label, '<p style="color:var(--text-secondary)">\u{1F512} ' +
      escapeHtml(e.planMessage || 'This feature is not included in your current plan.') + '</p>');
    return;
  }
  el.innerHTML = card(label, '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed(String(label || 'this screen').toLowerCase())) + '</p>');
}
// One funnel for every confirmation (kanban t_9d56667e). Two shapes are allowed and both live here:
// a callback — `confirmThen(msg, fn)` — and a plain question — `if (!confirmThen(msg)) return;`.
// Keeping both on ONE function is what lets a styled in-console dialog be swapped in here, once,
// without touching the call sites; and it is why no console module may call window.confirm directly.
function confirmThen(msg, fn) {
  const ok = window.confirm(msg);
  if (typeof fn === 'function') { if (ok) fn(); return; }
  return ok;
}
// (The line above must keep calling window.confirm — it IS the funnel; a rewrite pass that turned it
// into confirmThen() would recurse forever. Guarded in audits/t_9d56667e/10-confirm-funnel.py.)

async function loadWorkspaces() {
  try {
    const d = await API.get('/workspaces');
    WS.items = (d && Array.isArray(d.workspaces)) ? d.workspaces : [];
  } catch (e) {
    WS.items = [];
  }
  let cur = null;
  try { cur = JSON.parse(localStorage.getItem('crm_workspace') || 'null'); } catch (e) {}
  let match = null;
  if (cur && cur.id) match = WS.items.filter(function (w) { return w.id === cur.id; })[0];
  if (!match) match = WS.items.filter(function (w) { return w.is_default; })[0] || WS.items[0] || null;
  WS.current = match;
  if (match) { try { localStorage.setItem('crm_workspace', JSON.stringify(match)); } catch (e) {} }
  paintSwitcher();
}

function paintSwitcher() {
  const el = document.getElementById('wsCurrentName');
  if (el) el.textContent = WS.current ? WS.current.name : 'Account';
}

function toggleWsMenu() {
  const menu = document.getElementById('wsMenu');
  if (!menu) return;
  document.getElementById('userMenu').classList.remove('show');
  if (menu.classList.contains('show')) { menu.classList.remove('show'); return; }
  renderWsMenu();
  menu.classList.add('show');
}

async function renderWsMenu() {
  const menu = document.getElementById('wsMenu');
  if (!menu) return;
  try {
    const d = await API.get('/workspaces');
    WS.items = (d && Array.isArray(d.workspaces)) ? d.workspaces : [];
  } catch (e) { /* keep the last known list; the buttons still name the server's refusal */ }
  const admin = wsCanManage();
  let h = '<div style="padding:10px 14px 4px;font-size:.72rem;color:var(--text-secondary);text-transform:uppercase;letter-spacing:.4px">Accounts</div>';
  if (!WS.items.length) {
    h += '<div style="padding:6px 14px;font-size:.82rem;color:var(--text-secondary)">No accounts yet.</div>';
  }
  WS.items.forEach(function (w, i) {
    const cur = WS.current && WS.current.id === w.id;
    h += '<div style="display:flex;align-items:center;gap:6px;padding:6px 14px 2px">' +
      '<span style="flex:1;font-weight:' + (cur ? '600' : '400') + ';overflow:hidden;text-overflow:ellipsis;white-space:nowrap">' + escapeHtml(w.name) + '</span>' +
      (w.is_default ? '<span style="font-size:.68rem;color:var(--text-secondary)">default</span>' : '') +
      (cur ? '<span style="font-size:.8rem">&#10003;</span>' : '') +
      '</div>';
    h += '<div style="display:flex;gap:4px;padding:2px 14px 8px;border-bottom:1px solid var(--border,#2a2a2a)">' +
      (cur ? '' : '<button class="btn btn-ghost btn-xs" onclick="wsSwitch(' + i + ')">Switch</button>') +
      (admin ? '<button class="btn btn-ghost btn-xs" onclick="wsRename(' + i + ')">Rename</button>' : '') +
      (admin && !w.is_default ? '<button class="btn btn-ghost btn-xs" onclick="wsMakeDefault(' + i + ')">Make default</button>' : '') +
      // A control that can only ever answer 409 is worse than no control. The server now says whether
      // this account can be deleted, and why not when it cannot, so the row explains itself in place.
      (admin
        ? (w.can_delete === false
            ? '<button class="btn btn-ghost btn-xs" disabled title="' + escapeHtmlAttr(w.delete_blocked_reason || 'This account must keep at least one of these') + '">Delete</button>'
            : '<button class="btn btn-danger btn-xs" onclick="wsDelete(' + i + ')" data-can-delete="1">Delete</button>')
        : '') +
      '</div>';
  });
  h += '<div class="dropdown-divider"></div>';
  h += '<button class="dropdown-item" onclick="wsAdd()">➕ Add account</button>';
  if (STATE.user && STATE.user.platform_admin === true) {
    h += '<div class="dropdown-divider"></div>';
    h += '<div style="padding:8px 14px 4px;font-size:.72rem;color:var(--text-secondary);text-transform:uppercase;letter-spacing:.4px">Switch account</div>';
    h += '<div id="wsBizList" style="padding:2px 14px 8px"><span style="font-size:.8rem;color:var(--text-secondary)">Loading…</span></div>';
  }
  menu.innerHTML = h;
  if (STATE.user && STATE.user.platform_admin === true) wsLoadBusinesses();
}

async function dmCall(method, path, body) {
  const headers = { 'Content-Type': 'application/json' };
  if (STATE.token) headers['Authorization'] = 'Bearer ' + STATE.token;
  const opts = { method: method, headers: headers };
  if (body !== undefined) opts.body = JSON.stringify(body);
  const res = await fetch('/api' + path, opts);
  let data = null;
  try { data = await res.json(); } catch (_) {}
  if (res.status === 401) { logout(true); throw new Error('Session expired'); }
  if (!res.ok) {
    const pick = data ? [data.error, data.message, data.detail].find(function (v) {
      return typeof v === 'string' && v.trim();
    }) : null;
    throw new Error(pick || ('Request failed (' + res.status + ')'));
  }
  return data || {};
}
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
