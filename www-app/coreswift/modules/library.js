/* CoreSwift console module: library
 *
 * THE LIBRARY (David, 2026-12-15): ONE module — the sidebar says "Library", the page header says
 * "Library", and a row of tabs runs across the top. Legal is the FIRST tab, not the name of the
 * module. Every tab is a real screen this app already had; the seven content screens that used to
 * own standalone sidebar entries (Email templates, Message templates, Signatures, Knowledge base,
 * Training, Playbooks, Checklists) are tabs here now, and their old nav lines are gone.
 *
 * The Legal tab keeps its plumbing: the /api/legal-library routes, one resolver every consumer
 * reads at runtime, an account default per document and a per-item override. This module only
 * frames the screens — it does not copy or cache any of their data.
 */
const LIBRARY_TABS = [
  // THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18): browse and install the shipped playbooks
  // (80 playbooks, 9 categories, 16 packs) — the product, so it is the FIRST tab and the default.
  { id: 'playbook-library', label: 'Playbook library' },
  { id: 'legal-library', label: 'Legal' },
  { id: 'media', label: 'Media' },
  { id: 'email-templates', label: 'Email templates' },
  { id: 'templates', label: 'Message templates' },
  { id: 'signatures', label: 'Signatures' },
  { id: 'knowledge', label: 'Knowledge base' },
  { id: 'training', label: 'Training' },
  { id: 'playbooks', label: 'Playbooks' },
  { id: 'checklists', label: 'Checklists' }
];

// The module opens on the Playbook library. STATE.libraryTab remembers the open tab while the session lives; the
// address bar carries it too (tab=library&library=<sub tab>) so a link comes back to the same tab.
function libraryDefaultTab() {
  return 'playbook-library';
}

function libraryTabRow() {
  var cur = STATE.libraryTab || libraryDefaultTab();
  return LIBRARY_TABS.map(function (t) {
    var on = t.id === cur;
    return '<button type="button" role="tab" id="libtab-' + t.id + '" aria-selected="' + (on ? 'true' : 'false') + '"' +
      ' aria-controls="libraryTabPanel" tabindex="' + (on ? '0' : '-1') + '" class="lib-tab' + (on ? ' active' : '') + '"' +
      ' data-lib-tab="' + t.id + '" onclick="libraryOpenTab(\'' + t.id + '\')"' +
      ' style="background:none;border:0;border-bottom:2px solid ' + (on ? 'var(--accent)' : 'transparent') + ';' +
      'color:' + (on ? 'var(--text-primary)' : 'var(--text-secondary)') + ';font-weight:' + (on ? '700' : '500') + ';' +
      'padding:8px 12px;cursor:pointer;font-size:13px;white-space:nowrap">' + escapeHtml(t.label) + '</button>';
  }).join('');
}

TAB_RENDERERS['library'] = function libraryRenderer() {
  if (!STATE.libraryTab || !LIBRARY_TABS.some(function (t) { return t.id === STATE.libraryTab; })) {
    STATE.libraryTab = libraryDefaultTab();
  }
  return pageHeader('Library',
      'The things this account writes once and reuses: the legal text every surface reads, the templates, the signatures and the reference screens. Pick a tab — each one is a real screen.',
      '<button class="btn btn-secondary btn-sm" onclick="libraryOpenTab()">\u21bb Reload</button>') +
    '<div class="lib-tabs" role="tablist" aria-label="Library tabs" onkeydown="libraryTabKey(event)"' +
      ' style="display:flex;gap:4px;flex-wrap:wrap;border-bottom:1px solid var(--border);margin:0 0 16px">' +
      libraryTabRow() +
    '</div>' +
    '<div id="libraryTabPanel" role="tabpanel" aria-labelledby="libtab-' + (STATE.libraryTab || libraryDefaultTab()) + '"></div>';
};

TAB_LOADERS['library'] = function () { libraryOpenTab(STATE.libraryTab); };

// Open one Library tab in the panel below the tab strip. The tab's own renderer and loader run
// exactly as they did when the screen had its own sidebar entry.
function libraryOpenTab(subId) {
  var tabId = subId || STATE.libraryTab || libraryDefaultTab();
  if (!LIBRARY_TABS.some(function (t) { return t.id === tabId; })) tabId = libraryDefaultTab();
  STATE.libraryTab = tabId;
  Array.prototype.forEach.call(document.querySelectorAll('.lib-tab'), function (btn) {
    var on = btn.getAttribute('data-lib-tab') === tabId;
    btn.classList.toggle('active', on);
    btn.setAttribute('aria-selected', on ? 'true' : 'false');
    btn.setAttribute('tabindex', on ? '0' : '-1');
    btn.style.borderBottomColor = on ? 'var(--accent)' : 'transparent';
    btn.style.color = on ? 'var(--text-primary)' : 'var(--text-secondary)';
    btn.style.fontWeight = on ? '700' : '500';
  });
  var panel = document.getElementById('libraryTabPanel');
  if (!panel) return;
  panel.setAttribute('aria-labelledby', 'libtab-' + tabId);
  var fn = TAB_RENDERERS[tabId];
  if (!fn) {
    panel.innerHTML = placeholderPanel('Library', 'This tab has no screen in this app.', '📚');
  } else if (STATE.planLocked && STATE.planLocked[tabId] && !PLAN_LOCK_OWN_GATE[tabId]) {
    panel.innerHTML = planGatePanel(tabId);
  } else {
    panel.innerHTML = fn();
    a11yBindLabels(panel);
    if (TAB_LOADERS[tabId]) TAB_LOADERS[tabId]();
  }
  // Keep the address bar on the tab that is open, so a reload or a copied link returns HERE.
  try {
    var q = new URLSearchParams(window.location.search);
    q.set('tab', 'library');
    q.set('library', tabId);
    history.replaceState(null, '', window.location.pathname + '?' + q.toString() + (window.location.hash || ''));
  } catch (_) { /* an address-bar update must never break a screen switch */ }
  if (window.inlineGuidePage) window.inlineGuidePage(tabId);
}

// Left/Right arrows move between the tabs (the standard tab-row keyboard behaviour).
function libraryTabKey(ev) {
  if (!ev || (ev.key !== 'ArrowRight' && ev.key !== 'ArrowLeft' && ev.key !== 'Home' && ev.key !== 'End')) return;
  var i = LIBRARY_TABS.findIndex(function (t) { return t.id === STATE.libraryTab; });
  if (i < 0) i = 0;
  var n = LIBRARY_TABS.length;
  if (ev.key === 'ArrowRight') i = (i + 1) % n;
  else if (ev.key === 'ArrowLeft') i = (i - 1 + n) % n;
  else if (ev.key === 'Home') i = 0;
  else if (ev.key === 'End') i = n - 1;
  var next = LIBRARY_TABS[i];
  ev.preventDefault();
  libraryOpenTab(next.id);
  var btn = document.getElementById('libtab-' + next.id);
  if (btn && btn.focus) btn.focus();
}

// An old sidebar entry, bookmark, shortcut or link that names a screen which is now a Library tab
// lands on that tab instead of a dead id (switchTab asks this before switching).
function libraryLegacyAlias(id) {
  if (!id || id === 'library') return null;
  for (var i = 0; i < LIBRARY_TABS.length; i++) if (LIBRARY_TABS[i].id === id) return id;
  return null;
}

function libraryValidTab(id) {
  return LIBRARY_TABS.some(function (t) { return t.id === id; });
}

// The inline guide follows the screen actually open — the specific tab, not the module frame.
function libraryGuideKey() {
  return STATE.libraryTab || libraryDefaultTab();
}
