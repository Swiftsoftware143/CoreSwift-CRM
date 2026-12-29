/**
 * Inline Guide Widget v1.0 — per-app contextual help panel.
 *
 * Usage:
 *   1. Include this script in your app's HTML: <script src="/inline-guide-widget.js"></script>
 *   2. Define window.appGuidePages as a map of pageKey → { title, desc, actions, requires }
 *      `requires` is a list of plain sentences naming what must exist before the page can work
 *      ("a domain or subdomain with its DNS records"). It renders ABOVE the actions, in a warning tone,
 *      because a feature that cannot work must say so before the user tries it.
 *      BEFORE this script loads, or in a preceding <script> block.
 *
 * Page key matching:
 *   - First: exact match on `pathname + search` (with trailing slash stripped)
 *   - Then:  exact match on `pathname` only
 *   - Then:  prefix match on `pathname` (longest prefix wins)
 *   - For SPA hash routes, also matches against the hash value
 *
 * Each guide is per-app only — no cross-references between apps.
 */

(function(){
  'use strict';

  if (window.__inlineGuideLoaded) return;
  window.__inlineGuideLoaded = true;

  // ── config defaults ────────────────────────────────────────────
  if (typeof window.appGuidePages === 'undefined') window.appGuidePages = {};
  var LS_KEY = 'inline_guide_closed';

  // ── helpers ────────────────────────────────────────────────────
  function getClosed() {
    try { return JSON.parse(localStorage.getItem(LS_KEY) || '{}'); } catch(e) { return {}; }
  }
  function setClosed(key, val) {
    var o = getClosed();
    o[key] = val;
    try { localStorage.setItem(LS_KEY, JSON.stringify(o)); } catch(e) {}
  }
  /* kanban t_ff948669 — has this browser ever seen the panel open? `seenAnyGuide(true)` records it,
     `seenAnyGuide()` reads it. If localStorage is unavailable (private mode, blocked storage) the
     read answers TRUE, i.e. "already seen": the panel then never auto-opens rather than opening on
     every single load, which is the annoyance this flag exists to remove. */
  var SEEN_KEY = 'inline_guide_seen';
  /* Set the first time this page load decides to auto-open, so the MutationObserver (which re-runs
     updateGuide whenever the SPA paints) cannot close the panel again a moment after it opened. */
  var autoOpenedThisLoad = false;
  function seenAnyGuide(mark) {
    if (mark) { try { localStorage.setItem(SEEN_KEY, '1'); } catch(e) {} return true; }
    try { return localStorage.getItem(SEEN_KEY) === '1'; } catch(e) { return true; }
  }
  function esc(s) {
    if (!s) return '';
    return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
  }

  // ── resolve guide entry ────────────────────────────────────────
  // `forcedKey` is set by a SPA host through window.inlineGuidePage(tab). FunnelSwift's console
  // switches tabs in JS WITHOUT touching the path or the hash, so path/hash matching alone could
  // never follow it — the guide would sit on the first tab forever.
  var forcedKey = null;

  function getCurrentEntry() {
    var pages = window.appGuidePages || {};
    if (!Object.keys(pages).length) return null;

    if (forcedKey && pages[forcedKey]) return pages[forcedKey];

    var path = window.location.pathname.replace(/\/+$/, '') + window.location.search;
    var pathOnly = window.location.pathname.replace(/\/+$/, '');
    var hash = window.location.hash.replace(/^#/, '');

    // 1. exact match on path+query
    if (pages[path]) return pages[path];
    // 2. exact match on path only
    if (pages[pathOnly]) return pages[pathOnly];
    // 3. exact match on hash
    if (hash && pages[hash]) return pages[hash];
    // 4. prefix match on path (longest prefix)
    var candidates = Object.keys(pages).sort(function(a,b){ return b.length - a.length; });
    for (var i = 0; i < candidates.length; i++) {
      var k = candidates[i].replace(/\/+$/, '');
      if (pathOnly === k || pathOnly.startsWith(k + '/') || pathOnly.startsWith(k + '?')) return pages[candidates[i]];
    }
    // 5. prefix match on hash
    if (hash) {
      for (var i = 0; i < candidates.length; i++) {
        if (hash === candidates[i] || hash.startsWith(candidates[i] + '/') || hash.startsWith(candidates[i] + '?')) return pages[candidates[i]];
      }
    }
    return null;
  }

  // ── build widget DOM ───────────────────────────────────────────
  // `widget` (the container element) was NEVER declared - only created. `createWidget()` then threw
  // "widget is not defined", so the whole guide failed to render anywhere it was loaded, including
  // the affiliate portal. Found 2026-09-29 by driving the real page in Chromium.
  var widgetCreated = false;
  var widget, toggle, panel;

  function createWidget() {
    /* Re-create when the host wiped the DOM (WorkflowSwift's console rebuilds document.body
       on every render). A no-op for a host that never removes the widget. */
    if (widgetCreated && document.getElementById('inline-guide-widget')) return;
    widgetCreated = true;

    widget = document.createElement('div');
    widget.id = 'inline-guide-widget';
    widget.innerHTML =
      '<style>' +
      '#inline-guide-widget{position:fixed;bottom:24px;right:24px;z-index:99999;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif}' +
      /* A PILL NAMED "Guide", not a second "?" (David, 2026-12-29): two round question marks sat
         feet apart and read as the same button. This one is the help FOR THIS SCREEN, so it says so;
         the header "?" opens the Docs menu and looks nothing like it. */
      '#ig-toggle{border-radius:22px;padding:0 16px;height:44px;gap:8px;border:none;background:#4f46e5;color:#fff;font-size:14px;font-weight:600;font-family:inherit;cursor:pointer;box-shadow:0 4px 12px rgba(79,70,229,0.4);transition:transform .15s,box-shadow .15s;display:flex;align-items:center;justify-content:center;line-height:1;white-space:nowrap}' +
      '#ig-toggle:hover{transform:scale(1.08);box-shadow:0 6px 18px rgba(79,70,229,0.5)}' +
      '#ig-panel{position:fixed;bottom:80px;right:24px;width:360px;max-width:calc(100vw - 48px);background:#fff;border-radius:16px;box-shadow:0 8px 32px rgba(0,0,0,0.18);border:1px solid #e5e7eb;overflow:hidden;display:none;max-height:60vh;overflow-y:auto}' +
      '#ig-panel.open{display:block}' +
      '#ig-header{padding:16px 18px 12px;background:linear-gradient(135deg,#4f46e5,#3730a3);color:#fff;display:flex;align-items:center;justify-content:space-between}' +
      '#ig-header h3{margin:0;font-size:15px;font-weight:600}' +
      '#ig-close{background:rgba(255,255,255,0.2);border:none;color:#fff;width:28px;height:28px;border-radius:8px;cursor:pointer;font-size:16px;display:flex;align-items:center;justify-content:center;padding:0;line-height:1}' +
      '#ig-close:hover{background:rgba(255,255,255,0.35)}' +
      '#ig-body{padding:14px 18px 16px}' +
      '#ig-desc{font-size:14px;color:#374151;line-height:1.55;margin:0 0 12px}' +
      '#ig-actions-title{font-size:12px;font-weight:600;color:#6b7280;text-transform:uppercase;letter-spacing:.5px;margin:0 0 6px}' +
      '#ig-actions{list-style:none;padding:0;margin:0}' +
      '#ig-actions li{font-size:13px;color:#374151;padding:5px 0 5px 20px;position:relative}' +
      '#ig-actions li::before{content:"\u2192";position:absolute;left:2px;color:#4f46e5;font-weight:700}' +
      '#ig-needs{list-style:none;padding:0;margin:0 0 12px}' +
      '#ig-needs li{font-size:13px;color:#92400e;background:#fffbeb;border:1px solid #fde68a;border-radius:8px;padding:7px 9px;margin:0 0 6px;line-height:1.45}' +
      '#ig-needs-title{font-size:12px;font-weight:600;color:#b45309;text-transform:uppercase;letter-spacing:.5px;margin:0 0 6px}' +
      '#ig-dismiss{display:block;margin-top:12px;padding:8px 14px;border:1px solid #d1d5db;border-radius:8px;background:#fff;color:#6b7280;font-size:13px;cursor:pointer;text-align:center;width:100%}' +
      '#ig-dismiss:hover{background:#f9fafb}' +
      '</style>' +
      '<button id="ig-toggle" aria-label="Guide for this screen" title="Help for this screen">\uD83D\uDCA1 Guide</button>' +
      '<div id="ig-panel">' +
        '<div id="ig-header"><h3 id="ig-title">Help</h3><button id="ig-close" aria-label="Close guide">\u2715</button></div>' +
        '<div id="ig-body">' +
          '<p id="ig-desc"></p>' +
          '<p id="ig-needs-title" style="display:none">What this needs first</p>' +
          '<ul id="ig-needs" style="display:none"></ul>' +
          '<p id="ig-actions-title" style="display:none">What you can do here</p>' +
          '<ul id="ig-actions"></ul>' +
          '<button id="ig-dismiss">Don\'t show this again</button>' +
        '</div>' +
      '</div>';
    document.body.appendChild(widget);
    // MOUNTED, BUT NOT SHOWN, WITHOUT A SESSION. The console swaps its login form for the application without
    // reloading, so hiding (rather than refusing to mount) is what lets the guide appear the moment somebody
    // signs in — no reload, no second mount, one owner of the element.
    widget.style.display = hasSession() ? '' : 'none';

    toggle = document.getElementById('ig-toggle');
    panel = document.getElementById('ig-panel');
    var closeBtn = document.getElementById('ig-close');
    var dismissBtn = document.getElementById('ig-dismiss');

    toggle.addEventListener('click', function(){ panel.classList.toggle('open'); });
    closeBtn.addEventListener('click', function(){ panel.classList.remove('open'); });
    dismissBtn.addEventListener('click', function(){
      setClosed(getPageKey(), true);
      panel.classList.remove('open');
      toggle.style.display = 'none';
    });
  }

  function getPageKey() {
    var path = window.location.pathname.replace(/\/+$/, '') + window.location.search;
    var hash = window.location.hash.replace(/^#/, '');
    return hash || path;
  }

  function updateGuide() {
    createWidget();
    var entry = getCurrentEntry();
    var key = getPageKey();
    var closed = getClosed()[key];

    if (!entry) {
      toggle.style.display = 'none';
      panel.classList.remove('open');
      return;
    }

    toggle.style.display = 'flex';
    document.getElementById('ig-title').textContent = entry.title || 'Guide';
    document.getElementById('ig-desc').textContent = entry.desc || '';

    /* WHAT THIS FEATURE NEEDS FIRST. A page that cannot work until something is added says so HERE, in the
       guide the user already has open, instead of leaving them to work it out from an empty screen. Plain
       sentences naming the thing and where to add it; no links to hunt for. */
    var needsEl = document.getElementById('ig-needs');
    var needsTitle = document.getElementById('ig-needs-title');
    if (entry.requires && entry.requires.length) {
      needsTitle.style.display = 'block';
      needsEl.style.display = 'block';
      needsEl.innerHTML = entry.requires.map(function(r){ return '<li>' + esc(r) + '</li>'; }).join('');
    } else {
      needsTitle.style.display = 'none';
      needsEl.style.display = 'none';
      needsEl.innerHTML = '';
    }

    var actionsEl = document.getElementById('ig-actions');
    var actionsTitle = document.getElementById('ig-actions-title');
    if (entry.actions && entry.actions.length) {
      actionsTitle.style.display = 'block';
      actionsEl.innerHTML = entry.actions.map(function(a){ return '<li>' + esc(a) + '</li>'; }).join('');
    } else {
      actionsTitle.style.display = 'none';
      actionsEl.innerHTML = '';
    }

    // Show panel if not dismissed
    if (closed === true) {
      panel.classList.remove('open');
    } else if (!autoOpenedThisLoad && !seenAnyGuide()) {
      /* First screen this browser has ever opened: show it once, and leave it open for this page
         load (autoOpenedThisLoad stops the observer from closing it under the user). */
      autoOpenedThisLoad = true;
      seenAnyGuide(true);
      panel.classList.add('open');
    } else {
      /* kanban t_ff948669 — and after that, STAY CLOSED. It used to re-open on every screen load,
         covering the dashboard it describes; the round ? button is always there to open it. */
      panel.classList.remove('open');
    }
  }

  // ── host hooks ────────────────────────────────────────────────
  // Let the page tell the guide which screen is open, and let it refresh on demand.
  window.inlineGuidePage = function (key) { forcedKey = key; updateGuide(); };
  window.updateInlineGuide = updateGuide;

  // ── init ──────────────────────────────────────────────────────
  // Wait a tick for SPA to bootstrap
  setTimeout(updateGuide, 100);

  // Re-run on hash change (SPA navigation)
  window.addEventListener('hashchange', function(){
    setTimeout(updateGuide, 50);
  });

  // Also observe DOM mutations in case the SPA replaces content without hash change
  var observer = new MutationObserver(function(){
    var entry = getCurrentEntry();
    if (entry) {
      updateGuide();
    }
  });
  if (document.getElementById('app')) {
    observer.observe(document.getElementById('app'), { childList: true, subtree: true });
  }

  // ── session gate: NEVER IN FRONT OF THE LOGIN (David, 2026-11-18) ─────────────────────────────
  // Both the console and the admin panel serve their login form from the SAME page that later becomes
  // the application, so a widget that mounts on load appears to a stranger who has not signed in —
  // and the page it then explains is one they cannot see. There is one session key in both surfaces
  // (`crm_token`), so the widget waits for it: it mounts when a session exists, and it removes itself
  // if the session goes away (sign-out).
  //
  // 2026-11-19 (measured in Chromium on app.coreswiftcrm.com): these three helpers were inserted
  // INSIDE the hashchange listener above, so they were out of scope everywhere else. `createWidget()`
  // threw "hasSession is not defined" BEFORE it wired the toggle, and the timer threw
  // "syncWithSession is not defined" — the guide "?" button did nothing on every CoreSwift page load
  // and the console logged two ReferenceErrors plus a null-`style` TypeError. They belong at IIFE
  // scope, where the timer and createWidget() can both reach them.
  function hasSession() {
    try { return !!localStorage.getItem('crm_token'); } catch (e) { return false; }
  }

  // Bring the widget in line with the session, whenever that changes: shown after a login, removed
  // after a sign-out. Cheap, idempotent, and it cannot produce two widgets because it never creates one.
  function syncWithSession() {
    var widgetEl = document.getElementById('inline-guide-widget');
    var toggleEl = document.getElementById('ig-toggle');
    if (!hasSession()) {
      // Signed out: take the whole widget out of the page. `widgetCreated` is reset so the NEXT
      // sign-in on this same page (the console swaps its form for the app without a reload) builds
      // a fresh, fully wired widget instead of leaving a stripped one behind.
      if (widgetEl) widgetEl.remove();
      if (widgetCreated) {
        widgetCreated = false;
        widget = toggle = panel = null;
      }
      return;
    }
    // Signed in: if the widget is missing (sign-in after a sign-out on the same page, or a host that
    // wiped document.body), build it now. updateGuide() is the ONE builder; this only nudges it.
    if (!widgetEl || !toggleEl) {
      widgetCreated = false;
      widget = toggle = panel = null;
      updateGuide();
      return;
    }
    widgetEl.style.display = '';
  }

  // One timer, one owner: a login shows the guide, a sign-out removes it.
  setInterval(syncWithSession, 2000);
  syncWithSession();
})();
