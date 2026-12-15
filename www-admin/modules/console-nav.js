/* CoreSwift ADMIN console module: console-nav
 *
 * The sidebar mode switcher chrome (David fleet rule, 2026-12-15):
 *   - injects the styles for the [ My Workspace ] | [ Admin ] segmented toggle (`.mode-switch`),
 *     the empty-pillar note (`.nav-empty-note`) and the Integration Center catalogue grid
 *     (`.ic-*`, `.provider-*`);
 *   - injects the toggle's container (#consoleModeSwitch) at the top of the sidebar.
 * The behaviour (which mode, which menu) lives in modules/core.js (WORKSPACE_MENU / ADMIN_PILLARS /
 * renderSidebar / setConsoleMode); keeping the chrome in its own module means the console shell
 * page does not grow.
 */
(function () {
  var CSS = [
    '.mode-switch{display:flex;gap:4px;padding:10px 12px 2px;flex-shrink:0}',
    '.mode-switch .mode-btn{flex:1;padding:7px 6px;border-radius:8px;border:1px solid var(--border);background:var(--bg-primary);color:var(--text-secondary);font-family:inherit;font-size:.78rem;font-weight:600;cursor:pointer;white-space:nowrap}',
    '.mode-switch .mode-btn.active{background:var(--accent);border-color:var(--accent);color:#fff}',
    '.mode-switch .mode-btn:hover{color:var(--text-primary)}',
    '.sidebar.collapsed .mode-switch{display:none}',
    '.nav-empty-note{padding:8px 20px 12px;font-size:.76rem;line-height:1.45;color:var(--text-muted);white-space:normal}',
    '@media (max-width:768px){.sidebar .mode-switch{display:none!important}}',
    /* Integration Center catalogue grid */
    '.ic-bar{display:flex;flex-wrap:wrap;gap:12px;align-items:center;justify-content:space-between;margin-bottom:16px}',
    '.ic-count{font-size:.9rem;color:var(--text-secondary)}',
    '.ic-count strong{color:var(--text-primary);font-size:1.05rem}',
    '.ic-chips{display:flex;flex-wrap:wrap;gap:6px}',
    '.ic-chip{padding:6px 12px;border-radius:999px;border:1px solid var(--border);background:var(--bg-card);color:var(--text-secondary);font-family:inherit;font-size:.78rem;font-weight:600;cursor:pointer}',
    '.ic-chip:hover{color:var(--text-primary);border-color:var(--accent)}',
    '.ic-chip.active{background:var(--accent);border-color:var(--accent);color:#fff}',
    '.provider-cat{display:inline-block;font-size:.7rem;font-weight:600;letter-spacing:.3px;text-transform:uppercase;color:var(--text-secondary);background:var(--bg-secondary);border:1px solid var(--border);border-radius:999px;padding:2px 9px;margin-bottom:8px}',
    '.provider-signup{font-size:.78rem;color:var(--text-muted);margin-bottom:10px}',
    '.provider-meta{font-size:.74rem;color:var(--text-muted);margin-bottom:8px;display:flex;flex-wrap:wrap;gap:8px;align-items:center}',
    '.provider-actions{margin-top:6px}',
    '.provider-card.ic-editing{border-color:var(--accent)}',
    '.ic-form-title{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:6px}',
    '.ic-form-title .provider-cat{margin-bottom:0}',
    '.ic-form-desc{font-size:.84rem;color:var(--text-secondary);margin:0 0 12px}',
    '.ic-form-actions{display:flex;gap:8px;margin-top:6px}'
  ].join('\n');

  function injectCss() {
    if (document.getElementById('consoleNavCss')) return;
    var st = document.createElement('style');
    st.id = 'consoleNavCss';
    st.textContent = CSS;
    (document.head || document.documentElement).appendChild(st);
  }

  function injectSwitch() {
    if (document.getElementById('consoleModeSwitch')) return;
    var host = document.querySelector('.sidebar-search-wrap');
    if (!host || !host.parentNode) return;
    var box = document.createElement('div');
    box.id = 'consoleModeSwitch';
    box.className = 'mode-switch';
    box.setAttribute('role', 'group');
    box.setAttribute('aria-label', 'Console mode');
    box.style.display = 'none';
    host.parentNode.insertBefore(box, host);
  }

  function init() { injectCss(); injectSwitch(); }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();
})();
