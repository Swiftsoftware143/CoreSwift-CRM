/* CoreSwift ADMIN console module: recurring revenue (2026-12-05)
 *
 * The dashboard's stats tiles answer "what is in my pipeline". They never answered "what does this
 * install bill every month", which is the one number the operator's own objective is measured in.
 * `GET /api/billing/revenue` (platform-admin only) computes it server-side from the subscription
 * rows, excluding the operator's own, portfolio and probe workspaces — the browser only formats it.
 *
 * Painted ONLY from a successful read: a failed or forbidden read leaves the area empty rather than
 * printing a fabricated $0, because a revenue figure that cannot fail is not a measurement.
 */
(function () {
  var CURRENCY = { style: 'currency', currency: 'USD', maximumFractionDigits: 0 };
  var CURRENCY2 = { style: 'currency', currency: 'USD', maximumFractionDigits: 2 };

  function money(cents, exact) {
    var n = Number(cents);
    if (!isFinite(n)) return '—';
    try { return (n / 100).toLocaleString(undefined, exact ? CURRENCY2 : CURRENCY); }
    catch (_) { return '$' + (n / 100).toFixed(2); }
  }

  function esc(s) {
    var d = document.createElement('div');
    d.textContent = String(s == null ? '' : s);
    return d.innerHTML;
  }

  async function loadRevenueCard() {
    var box = document.getElementById('dashboardExtra');
    if (!box) return;
    if (typeof isPlatformUser === 'function' && !isPlatformUser()) return;
    var r;
    try { r = await API.get('/billing/revenue'); } catch (_) { box.innerHTML = ''; return; }
    if (!r || typeof r.mrr_cents !== 'number') { box.innerHTML = ''; return; }

    var paying = Number(r.paying_customers) || 0;
    var mrr = Number(r.mrr_cents) || 0;
    var own = Number(r.own_workspaces) || 0;
    var ownSeats = Number(r.own_seats_cents) || 0;
    var free = Number(r.customers_on_free) || 0;
    var trials = Number(r.trials) || 0;
    var tests = Number(r.test_workspaces) || 0;

    var html = '<div class="card" data-console="recurring-revenue" style="margin-top:16px">'
      + '<div style="display:flex;justify-content:space-between;align-items:flex-start;gap:12px;flex-wrap:wrap">'
      + '<div><div style="font-size:12px;color:#64748b;text-transform:uppercase;letter-spacing:.04em">Recurring revenue</div>'
      + '<div style="font-size:26px;font-weight:800" data-revenue="mrr">' + money(mrr) + '<span style="font-size:14px;font-weight:600;color:#64748b"> / month</span></div>'
      + '<div style="color:#475569;font-size:13px">' + money(mrr * 12) + ' a year at today\'s subscriptions · '
      + paying + (paying === 1 ? ' paying customer' : ' paying customers') + '</div></div>'
      + '<button type="button" class="btn btn-secondary" data-open-billing="1">Plans &amp; Billing</button>'
      + '</div>';

    if (paying === 0) {
      html += '<div style="margin-top:10px;color:#475569;font-size:13px">'
        + (own > 0
          ? 'No customer workspace is on a paid plan yet. ' + own + ' of your own or portfolio workspaces sit on paid plans ('
            + money(ownSeats) + ' a month if they were customers) — they are deliberately kept out of the figure above.'
          : 'No workspace is on a paid plan yet.')
        + '</div>';
    }

    var parts = [];
    parts.push(Number(r.customers_total) + ' customer workspace' + (Number(r.customers_total) === 1 ? '' : 's'));
    if (free > 0) parts.push(free + ' on Free');
    if (trials > 0) parts.push(trials + ' on a trial (bills nothing yet)');
    if (own > 0) parts.push(own + ' of your own/portfolio — excluded');
    if (tests > 0) parts.push(tests + ' probe row' + (tests === 1 ? '' : 's') + ' — excluded');
    html += '<div style="margin-top:8px;color:#64748b;font-size:12px">' + esc(parts.join(' · ')) + '</div>';

    var plans = Array.isArray(r.by_plan) ? r.by_plan : [];
    if (plans.length) {
      html += '<table class="table" style="margin-top:12px"><thead><tr><th>Plan</th><th>Customers</th><th style="text-align:right">Monthly</th><th style="text-align:right">Share</th></tr></thead><tbody>';
      plans.forEach(function (p) {
        html += '<tr><td>' + esc(p.name || p.slug) + '</td><td>' + (Number(p.workspaces) || 0) + '</td>'
          + '<td style="text-align:right">' + money(p.mrr_cents) + '</td>'
          + '<td style="text-align:right">' + (Number(p.share_pct) || 0) + '%</td></tr>';
      });
      html += '</tbody></table>';
    }

    var risk = Array.isArray(r.at_risk) ? r.at_risk : [];
    if (risk.length) {
      html += '<div style="margin-top:10px;padding:8px 10px;border-radius:6px;background:#fef3c7;color:#92400e;font-size:13px">'
        + 'Owed but not taken: ' + risk.map(function (x) { return esc(x.name || x.workspace) + ' — ' + money(x.monthly_cents) + '/mo past due'; }).join('; ')
        + '. Past-due seats are not inside the figure above.</div>';
    }

    html += '<div style="margin-top:10px;color:#64748b;font-size:12px">' + esc(r.note || '') + '</div></div>';
    box.innerHTML = html;
    var btn = box.querySelector('[data-open-billing]');
    if (btn) btn.onclick = function () { switchTab('billing'); };
  }

  // Chain onto the dashboard loader AFTER it paints its own tiles, so the card sits under them and a
  // slow revenue read can never blank the stats. `TAB_LOADERS.dashboard` is registered by
  // dashboard.min.js, which this file is loaded after.
  if (typeof TAB_LOADERS !== 'undefined' && typeof TAB_LOADERS['dashboard'] === 'function') {
    var inner = TAB_LOADERS['dashboard'];
    TAB_LOADERS['dashboard'] = async function () { await inner(); await loadRevenueCard(); };
  }
  window.csLoadRevenueCard = loadRevenueCard;
})();
