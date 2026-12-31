/* CoreSwift admin console module: ADMIN ANALYTICS (CARD 20)
 *
 * Company-wide numbers ONLY (David, 2026-12-29): totals across the platform, never one tenant's
 * numbers. Five tabs: Overview, Sister companies, Tenants, Money, Health. Sister companies and
 * Tenants are two lists, each row carrying "Switch into account" (the SAME impersonation door the
 * Users list uses — never a per-tenant analytics page). "My account" opens the admin's own account
 * dashboard, the same one every client sees.
 */

(function () {
  var AA = { tab: 'overview', preset: '30d', data: {}, err: null, loading: false };
  window.CS_AA = AA;

  var TABS = [
    { id: 'overview', label: 'Overview' },
    { id: 'sister-companies', label: 'Sister companies' },
    { id: 'tenants', label: 'Tenants' },
    { id: 'money', label: 'Money' },
    { id: 'health', label: 'Health' }
  ];
  var PRESETS = [
    { id: 'today', label: 'Today' },
    { id: '7d', label: '7 days' },
    { id: '30d', label: '30 days' },
    { id: '90d', label: '90 days' }
  ];

  function esc(v) {
    return (typeof escapeHtml === 'function') ? escapeHtml(v === null || v === undefined ? '' : String(v)) :
      String(v === null || v === undefined ? '' : v).replace(/[&<>"']/g, function (c) {
        return ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c];
      });
  }

  function injectStyle() {
    if (document.getElementById('csAaStyle')) return;
    var st = document.createElement('style');
    st.id = 'csAaStyle';
    st.textContent =
      '.cs-aa{max-width:1240px}' +
      '.cs-aa-head{display:flex;justify-content:space-between;align-items:flex-start;gap:12px;flex-wrap:wrap;margin-bottom:10px}' +
      '.cs-aa-head h2{margin:0;font-size:1.35rem}' +
      '.cs-aa-sub{display:block;font-size:13px;color:var(--text-secondary);margin-top:2px}' +
      '.cs-aa-bar{display:flex;gap:10px;flex-wrap:wrap;align-items:center;background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:10px 12px;margin-bottom:10px}' +
      '.cs-aa-seg{display:flex;gap:4px;flex-wrap:wrap}' +
      '.cs-aa-seg button{border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary);padding:5px 10px;border-radius:8px;font-size:12.5px;cursor:pointer}' +
      '.cs-aa-seg button.on{background:#2563eb;border-color:#2563eb;color:#fff}' +
      '.cs-aa-tabs{display:flex;gap:6px;flex-wrap:wrap;margin-bottom:12px}' +
      '.cs-aa-tabs button{border:1px solid var(--border);background:var(--bg-card);color:var(--text-secondary);padding:8px 14px;border-radius:999px;font-size:13.5px;font-weight:600;cursor:pointer}' +
      '.cs-aa-tabs button.on{background:var(--bg-active,#2d3152);color:var(--text-primary);border-color:#2563eb}' +
      '.cs-aa-tiles{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin-bottom:14px}' +
      '.cs-aa-tile{background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:14px;min-width:0}' +
      '.cs-aa-tile .lbl{font-size:12.5px;color:var(--text-secondary);line-height:1.3;min-height:2.6em}' +
      '.cs-aa-tile .val{font-size:1.55rem;font-weight:700;margin:6px 0 2px}' +
      '.cs-aa-tile .cmp{font-size:12px;color:var(--text-secondary)}.cs-aa-tile .cmp.up{color:#10b981}.cs-aa-tile .cmp.down{color:#f59e0b}' +
      '.cs-aa-tile .note{font-size:11.5px;color:var(--text-muted);margin-top:6px;line-height:1.35}' +
      '.cs-aa-tile .rows{margin-top:8px;border-top:1px solid var(--border);padding-top:6px;display:flex;flex-direction:column;gap:3px}' +
      '.cs-aa-tile .rows .r{display:flex;justify-content:space-between;gap:8px;font-size:12px;color:var(--text-secondary)}' +
      '.cs-aa-tile .rows .r b{color:var(--text-primary)}' +
      '.cs-aa-card{background:var(--bg-card);border:1px solid var(--border);border-radius:12px;padding:14px;margin-bottom:14px}' +
      '.cs-aa-card h3{margin:0 0 8px;font-size:15px}' +
      '.cs-aa-tbl{width:100%;border-collapse:collapse;font-size:13px}' +
      '.cs-aa-tbl th,.cs-aa-tbl td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--border)}' +
      '.cs-aa-tbl th{color:var(--text-secondary);font-weight:600}' +
      '.cs-aa-tbl .btn-xs{border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary);border-radius:7px;font-size:12px;padding:4px 9px;cursor:pointer}' +
      '.cs-aa-empty{font-size:13px;color:var(--text-muted);padding:8px 0}' +
      '@media (max-width:900px){.cs-aa-tiles{grid-template-columns:repeat(2,minmax(0,1fr))}}' +
      '@media (max-width:520px){.cs-aa-tiles{grid-template-columns:repeat(2,minmax(0,1fr))}.cs-aa-tiles .val{font-size:1.35rem}}';
    document.head.appendChild(st);
  }

  function tileHtml(t) {
    if (!t) return '';
    var cls = '', arrow = '';
    if (t.delta_pct !== null && t.delta_pct !== undefined) {
      if (t.delta_pct > 0) { cls = 'up'; arrow = '▲ '; }
      else if (t.delta_pct < 0) { cls = 'down'; arrow = '▼ '; }
    }
    var rows = (t.rows || []).map(function (r) {
      var v = (r.display !== undefined && r.display !== null) ? r.display : r.value;
      return '<div class="r"><span>' + esc(r.name) + '</span><b>' + esc(v) + '</b></div>';
    }).join('');
    return '<div class="cs-aa-tile"><div class="lbl">' + esc(t.label) + '</div>' +
      '<div class="val">' + esc(t.display) + '</div>' +
      (t.compare ? '<div class="cmp ' + cls + '">' + arrow + esc(t.compare) + '</div>' : '') +
      (t.note ? '<div class="note">' + esc(t.note) + '</div>' : '') +
      (rows ? '<div class="rows">' + rows + '</div>' : '') + '</div>';
  }

  function numbersHtml(n) {
    if (!n) return '';
    var tiles = [
      { label: 'Accounts', display: String(n.accounts_total), compare: 'All accounts in this group', value: n.accounts_total },
      { label: 'New this period', display: String((n.accounts_new || {}).value || 0), compare: ((n.accounts_new || {}).prev || 0) + ' on the period before' },
      { label: 'Active in the last 30 days', display: String(n.active_30_days), compare: 'An account with a sign-in in the last 30 days' },
      { label: 'Contacts stored', display: String(n.contacts_stored), compare: 'Active contacts' },
      { label: 'Emails sent', display: String((n.emails_sent || {}).value || 0), compare: ((n.emails_sent || {}).prev || 0) + ' on the period before' },
      { label: 'AI cost', display: '$' + Number(n.ai_cost_usd || 0).toFixed(2), compare: 'Estimate', note: n.ai_cost_note },
      { label: 'Closed accounts', display: String(n.accounts_closed), compare: 'Accounts closed' },
      { label: 'Accounts per plan', display: String(n.accounts_total), compare: 'By plan they are on',
        rows: (n.accounts_per_plan || []).map(function (p) { return { name: p.name, value: p.value, display: String(p.value) }; }) }
    ];
    return '<div class="cs-aa-tiles">' + tiles.map(tileHtml).join('') + '</div>';
  }

  function accountListHtml(accounts, withAgency) {
    if (!accounts || !accounts.length) return '<div class="cs-aa-empty">No accounts in this group yet.</div>';
    var head = '<tr><th>Account</th><th>Plan</th><th>Status</th><th>Last active</th>' +
      (withAgency ? '<th>Powered by</th>' : '') + '<th></th></tr>';
    var rows = accounts.map(function (a) {
      if (a.id && typeof TENANT_NAMES !== 'undefined') TENANT_NAMES[a.id] = a.name;
      var status = a.status === 'active' ? '<span class="badge badge-success">active</span>' :
        a.status === 'closed' ? '<span class="badge badge-muted">closed</span>' : '<span class="badge badge-muted">unknown</span>';
      var agency = '';
      if (withAgency) {
        if (a.is_agency) {
          agency = a.hide_powered_by
            ? '<span class="badge badge-muted">hidden</span> <button class="btn-xs" onclick="csAaSetPoweredBy(\'' + esc(a.id) + '\', false)">Show line</button>'
            : '<span class="badge badge-success">shown</span> <button class="btn-xs" onclick="csAaSetPoweredBy(\'' + esc(a.id) + '\', true)">Hide Powered by</button>';
        } else {
          agency = '<span style="color:var(--text-muted)">—</span>';
        }
      }
      return '<tr><td><b>' + esc(a.name) + '</b>' + (a.owner_email ? '<div style="font-size:11.5px;color:var(--text-muted)">' + esc(a.owner_email) + '</div>' : '') + '</td>' +
        '<td>' + esc(a.plan || 'No plan') + '</td><td>' + status + '</td>' +
        '<td>' + esc(a.last_active || 'never') + '</td>' +
        (withAgency ? '<td>' + agency + '</td>' : '') +
        '<td><button class="btn-xs" onclick="csAaSwitchInto(\'' + esc(a.id) + '\')">Switch into account</button></td></tr>';
    }).join('');
    return '<div style="overflow-x:auto"><table class="cs-aa-tbl"><thead>' + head + '</thead><tbody>' + rows + '</tbody></table></div>';
  }

  function render() {
    injectStyle();
    var wrap = document.getElementById('csAaWrap');
    if (!wrap) return;
    if (AA.loading && !AA.data[AA.tab]) {
      wrap.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading company-wide analytics...</div>';
      return;
    }
    if (AA.err) {
      wrap.innerHTML = '<div class="cs-aa"><div class="cs-aa-card"><h3>Analytics</h3><p style="color:var(--text-secondary)">' +
        esc(AA.err) + '</p><button class="btn btn-secondary btn-sm" onclick="csAaLoad()">Try again</button></div></div>';
      return;
    }
    var d = AA.data[AA.tab];
    var h = '<div class="cs-aa">' +
      '<div class="cs-aa-head"><div><h2>Analytics</h2><span class="cs-aa-sub">Company-wide numbers only — every account on the platform' +
      (d && d.range ? ' · ' + esc(d.range.from) + ' to ' + esc(d.range.to) : '') + '</span></div>' +
      '<div><button class="btn btn-secondary btn-sm" onclick="csAaMyAccount()">My account</button></div></div>' +
      '<div class="cs-aa-bar"><div class="cs-aa-seg" role="group" aria-label="Date range">' +
      PRESETS.map(function (p) {
        return '<button class="' + (AA.preset === p.id ? 'on' : '') + '" onclick="csAaSetPreset(\'' + p.id + '\')">' + esc(p.label) + '</button>';
      }).join('') + '</div></div>' +
      '<div class="cs-aa-tabs" role="tablist">' + TABS.map(function (t) {
        return '<button role="tab" aria-selected="' + (AA.tab === t.id) + '" class="' + (AA.tab === t.id ? 'on' : '') +
          '" onclick="csAaSetTab(\'' + t.id + '\')">' + esc(t.label) + '</button>';
      }).join('') + '</div>';
    if (!d) {
      h += '<div class="loading-wrap"><div class="spinner"></div> Loading...</div>';
    } else if (AA.tab === 'overview') {
      h += '<div class="cs-aa-tiles">' + (d.tiles || []).map(tileHtml).join('') + '</div>';
    } else if (AA.tab === 'sister-companies') {
      h += numbersHtml(d.numbers) + '<div class="cs-aa-card"><h3>Sister companies</h3>' +
        '<div class="cs-aa-empty" style="margin-bottom:8px">David\'s businesses as ONE group. Each one signs in like a client and sees only its own account.</div>' +
        accountListHtml(d.accounts, false) + '</div>';
    } else if (AA.tab === 'tenants') {
      h += numbersHtml(d.numbers) + '<div class="cs-aa-card"><h3>Tenants</h3>' +
        '<div class="cs-aa-empty" style="margin-bottom:8px">Paying and free client accounts. The Powered by switch is only for agency accounts.</div>' +
        accountListHtml(d.accounts, true) + '</div>';
    } else if (AA.tab === 'money') {
      if (!d.available) {
        h += '<div class="cs-aa-card"><h3>Money</h3><div class="cs-aa-empty">' + esc(d.note || '') + '</div></div>';
      } else {
        h += '<div class="cs-aa-card"><h3>Money — ' + esc(d.processor || '') + '</h3>' +
          '<div class="cs-aa-empty" style="margin-bottom:8px">' + esc(d.note || '') + '</div>' +
          '<div class="cs-aa-tiles">' + (d.tiles || []).map(tileHtml).join('') + '</div></div>';
      }
    } else if (AA.tab === 'health') {
      h += '<div class="cs-aa-tiles">' + (d.tiles || []).map(tileHtml).join('') + '</div>';
      h += '<div class="cs-aa-card"><h3>Broken connections</h3>';
      var b = d.broken_connections || [];
      if (!b.length) {
        h += '<div class="cs-aa-empty">Every connection to the other apps is answering.</div>';
      } else {
        h += '<div style="overflow-x:auto"><table class="cs-aa-tbl"><thead><tr><th>Account</th><th>App</th><th>Status</th><th>What it said</th></tr></thead><tbody>' +
          b.map(function (x) {
            return '<tr><td>' + esc(x.account) + '</td><td>' + esc(x.app) + '</td><td>' + esc(x.status) + '</td><td>' + esc(x.error || '—') + '</td></tr>';
          }).join('') + '</tbody></table></div>';
      }
      h += '</div><div class="cs-aa-card"><h3>API errors</h3><div class="cs-aa-empty">' + esc(d.api_errors_note || '') + '</div></div>';
    }
    h += '</div>';
    wrap.innerHTML = h;
  }

  var ENDPOINT = {
    'overview': '/admin/analytics/overview',
    'sister-companies': '/admin/analytics/sister-companies',
    'tenants': '/admin/analytics/tenants',
    'money': '/admin/analytics/money',
    'health': '/admin/analytics/health'
  };

  window.csAaLoad = async function () {
    AA.loading = true;
    AA.err = null;
    render();
    try {
      var d = await API.get(ENDPOINT[AA.tab] + '?preset=' + encodeURIComponent(AA.preset));
      AA.data[AA.tab] = d;
      AA.loading = false;
      render();
    } catch (e) {
      AA.loading = false;
      AA.err = 'Company-wide analytics could not be loaded just now. Please try again in a moment.';
      render();
    }
  };
  window.csAaSetTab = function (t) {
    AA.tab = t;
    if (AA.data[t] && AA.data[t].range && AA.data[t].range.preset === AA.preset) { render(); return; }
    csAaLoad();
  };
  window.csAaSetPreset = function (p) {
    AA.preset = p;
    AA.data = {};
    csAaLoad();
  };
  window.csAaSwitchInto = function (tenantId) {
    if (typeof crmImpersonate === 'function') crmImpersonate(tenantId);
  };
  window.csAaMyAccount = function () {
    if (typeof setConsoleMode === 'function') setConsoleMode('workspace');
    if (typeof switchTab === 'function') switchTab('dashboard');
  };
  window.csAaSetPoweredBy = async function (tenantId, hide) {
    try {
      await API.call('PUT', '/admin/tenants/' + encodeURIComponent(tenantId) + '/powered-by', { hide: !!hide });
      toast(hide ? 'Powered by line hidden for this agency' : 'Powered by line shown again', 'success');
      delete AA.data['tenants'];
      csAaLoad();
    } catch (e) {
      toast((e && e.message) || 'Could not change the Powered by setting', 'error');
    }
  };

  if (typeof TAB_RENDERERS !== 'undefined') {
    TAB_RENDERERS['admin-analytics'] = function () {
      return '<div id="csAaWrap"><div class="loading-wrap"><div class="spinner"></div> Loading company-wide analytics...</div></div>';
    };
    TAB_LOADERS['admin-analytics'] = function () { return window.csAaLoad(); };
  }
})();
