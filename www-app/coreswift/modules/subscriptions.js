/* CoreSwift console module: subscriptions
 * SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15): the subscription book, the
 * report (active, monthly recurring revenue, new, canceled, recovered payments), one
 * subscription in full (its record, the reminders scheduled/sent — the legal record — its renewal
 * charges and the terms the customer accepted), reminder-copy approval for a recurring item before
 * it goes on sale, the keeping-them (retention) switches, and the "run due now" button.
 */

let SUB_ROWS = [];
let SUB_REPORT = null;
let SUB_SETTINGS = null;
let SUB_RETENTION = [];
let SUB_ITEMS = [];
let SUB_OPEN = null;
let SUB_DETAIL = null;
let SUB_PREVIEW = null;
let SUB_FILTER = { status: '', q: '' };
let SUB_MSG = '';

function subMoney(cents, cur) {
  const v = (Number(cents || 0) / 100).toFixed(2);
  return (cur === 'USD' || !cur ? '$' : '') + v + (cur && cur !== 'USD' ? ' ' + cur : '');
}

function subDate(s) {
  if (!s) return '—';
  try {
    return new Date(s).toLocaleDateString(undefined, { year: 'numeric', month: 'long', day: 'numeric' });
  } catch (_) {
    return String(s);
  }
}

function subStatusClass(st) {
  if (st === 'past_due') return 'color:var(--error,#b42318)';
  if (st === 'active' || st === 'trialing') return 'color:var(--success,#0f7b3e)';
  return 'color:var(--text-secondary)';
}

function subscriptionsShell() {
  return '<h2>Subscriptions</h2>' +
    '<p class="config-desc" id="subGuideLine">A subscription record is created automatically when someone buys a recurring item: plan, price, start date, renewal date, trial end, the card\'s last four digits and its status (Trial, Active, Past due, Paused, Canceling, Canceled). Its reminders are scheduled from that record — yearly renewal 30 and 7 days before, monthly renewal 3 days before where required by the customer\'s location or when they ask, trial ending 3 days before, a price increase at least 30 days before, card expiring 30 and 7 days before, and payment received right away. They are service messages: the message cap and the sales stop rules never block them, and they carry no sales offer. A recurring item goes on sale only after you review every reminder message and its timing and approve them. Cancelling is one click online from any reminder; it asks one optional reason and offers one matching option, and the cancel button stays visible.</p>' +
    '<div id="subWrap" data-ops="subscriptions"><div class="loading-wrap"><div class="spinner"></div> Loading subscriptions...</div></div>';
}

async function subscriptionsLoad() {
  const wrap = document.getElementById('subWrap');
  if (!wrap) return;
  try {
    const qs = [];
    if (SUB_FILTER.status) qs.push('status=' + encodeURIComponent(SUB_FILTER.status));
    if (SUB_FILTER.q) qs.push('q=' + encodeURIComponent(SUB_FILTER.q));
    const res = await API.get('/subscriptions' + (qs.length ? '?' + qs.join('&') : ''));
    SUB_ROWS = res.subscriptions || [];
    SUB_REPORT = res.report || {};
    SUB_SETTINGS = res.settings || {};
    const [ret, prods] = await Promise.all([
      API.get('/subscriptions/retention').catch(function () { return { retention: [] }; }),
      API.get('/products').catch(function () { return {}; })
    ]);
    SUB_RETENTION = ret.retention || [];
    const all = (prods.products || prods.items || []);
    SUB_ITEMS = all.filter(function (p) { return p.interval && p.interval !== 'one_off'; });
    subscriptionsRender();
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">Could not read the subscriptions: ' + escapeHtml(e.message || 'request failed') + '</p></div></div>';
  }
}

function subscriptionsRender() {
  const wrap = document.getElementById('subWrap');
  if (!wrap) return;
  const r = SUB_REPORT || {};
  const s = SUB_SETTINGS || {};
  let html = '';
  if (SUB_MSG) {
    html += '<div class="card" style="margin-bottom:12px"><div class="card-body"><p style="margin:0" data-ops="subscription-message">' + escapeHtml(SUB_MSG) + '</p></div></div>';
  }
  // The report
  html += card('📈 The report',
    '<div data-ops="subscription-report" style="display:flex;gap:18px;flex-wrap:wrap">' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Active subscriptions</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.active_subscriptions || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Monthly recurring revenue</div><div style="font-size:22px;font-weight:700">' + escapeHtml(r.mrr_label || subMoney(r.mrr_cents, r.currency)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">New (30 days)</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.new_30d || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Canceled (30 days)</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.canceled_30d || 0)) + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Recovered payments (30 days)</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.recovered_payments_30d || 0)) + ' · ' + escapeHtml(r.recovered_label_30d || '') + '</div></div>' +
      '<div><div style="font-size:12px;color:var(--text-secondary)">Past due / Paused / Canceling</div><div style="font-size:22px;font-weight:700">' + escapeHtml(String(r.past_due || 0)) + ' / ' + escapeHtml(String(r.paused || 0)) + ' / ' + escapeHtml(String(r.canceling || 0)) + '</div></div>' +
    '</div>' +
    '<p style="margin:10px 0 0;font-size:13px;color:var(--text-secondary)" data-ops="subscription-settings">' + escapeHtml(s.reason || '') + '</p>',
    '<button class="btn btn-secondary btn-sm" data-ops="subscription-run-due" onclick="subRunDue()">Run due reminders &amp; renewals now</button>');
  // The book
  let rowsHtml = '';
  if (!SUB_ROWS.length) {
    rowsHtml = '<p style="margin:0;color:var(--text-secondary)">No subscriptions yet. One is created automatically when someone buys a recurring item (or a sibling app reports a recurring purchase).</p>';
  } else {
    rowsHtml = '<div style="display:grid;gap:6px">';
    SUB_ROWS.forEach(function (x) {
      rowsHtml += '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:8px 0;border-bottom:1px solid var(--border,#eee)" data-ops="subscription-row" data-id="' + escapeHtmlAttr(x.id) + '">' +
        '<div><b>' + escapeHtml(x.product_name) + '</b> · ' + escapeHtml(x.contact_name || '') + (x.contact_email ? ' (' + escapeHtml(x.contact_email) + ')' : '') +
        '<div style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(x.amount_label) + ' / ' + escapeHtml(x.interval) + ' · renewal ' + escapeHtml(subDate(x.renewal_date)) + ' · ' + escapeHtml(x.card_label || '') + '</div></div>' +
        '<div style="display:flex;gap:8px;align-items:center"><span style="' + subStatusClass(x.status) + ';font-weight:600">' + escapeHtml(x.status_label) + '</span>' +
        '<button class="btn btn-secondary btn-sm" data-ops="subscription-open" onclick="subOpenSub(\'' + x.id + '\')">Open</button></div></div>';
    });
    rowsHtml += '</div>';
  }
  html += card('📚 Subscriptions',
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px">' +
      '<select id="subStatusFilter" onchange="SUB_FILTER.status=this.value;subscriptionsLoad()"><option value="">All statuses</option><option value="trialing">Trial</option><option value="active">Active</option><option value="past_due">Past due</option><option value="paused">Paused</option><option value="canceling">Canceling</option><option value="canceled">Canceled</option></select>' +
      '<input id="subSearch" placeholder="Search plan or customer" value="' + escapeHtmlAttr(SUB_FILTER.q) + '" onchange="SUB_FILTER.q=this.value;subscriptionsLoad()">' +
    '</div>' + rowsHtml);
  // The one opened subscription
  if (SUB_DETAIL) html += subDetailHtml();
  // Reminder approval for recurring items
  html += subItemsHtml();
  // Retention (draft)
  html += subRetentionHtml();
  wrap.innerHTML = html;
}

function subDetailHtml() {
  const d = SUB_DETAIL || {};
  const sub = d.subscription || {};
  const notices = d.notices || [];
  const charges = d.charges || [];
  const terms = d.terms_acceptances || [];
  let html = '<div class="card" style="margin-top:14px" data-ops="subscription-detail"><div class="card-body">' +
    '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap"><h3 style="margin:0">' + escapeHtml(sub.product_name || 'Subscription') + ' — ' + escapeHtml(sub.contact_name || '') + '</h3>' +
    '<span style="' + subStatusClass(sub.status) + ';font-weight:700" data-ops="subscription-status">' + escapeHtml(sub.status_label || '') + '</span></div>' +
    '<p style="margin:8px 0;font-size:13px;color:var(--text-secondary)">' + escapeHtml(sub.amount_label || '') + ' / ' + escapeHtml(sub.interval) + ' · started ' + escapeHtml(subDate(sub.started_at)) + ' · renewal ' + escapeHtml(subDate(sub.renewal_date)) + ' · ' + escapeHtml(sub.card_label || '') + (sub.next_amount_cents ? ' · new price ' + escapeHtml(subMoney(sub.next_amount_cents, sub.currency)) + ' from ' + escapeHtml(subDate(sub.price_change_at)) : '') + '</p>' +
    '<p style="margin:6px 0;font-size:13px">Customer page: <a href="' + escapeHtmlAttr(sub.portal_url || '#') + '" target="_blank" rel="noopener">' + escapeHtml(sub.portal_url || '') + '</a></p>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:10px 0">' +
      (sub.status !== 'paused' && sub.status !== 'canceled' && sub.status !== 'cancelled' ? '<button class="btn btn-secondary btn-sm" onclick="subPause()">Pause</button>' : '') +
      (sub.status === 'paused' || sub.status === 'canceling' ? '<button class="btn btn-secondary btn-sm" onclick="subResume()">Resume</button>' : '') +
      (sub.status !== 'canceled' && sub.status !== 'cancelled' ? '<button class="btn btn-secondary btn-sm" onclick="subCancel(false)">Cancel at period end</button><button class="btn btn-secondary btn-sm" onclick="subCancel(true)">Cancel now</button>' : '') +
      (sub.reminders_enabled ? '<button class="btn btn-secondary btn-sm" onclick="subRemindersOff()">Turn reminders off</button>' : '<button class="btn btn-secondary btn-sm" onclick="subRemindersOn()">Turn reminders on</button>') +
    '</div>' +
    '<h4 style="margin:14px 0 6px">Reminders &amp; notices (the legal record)</h4>' +
    (notices.length ? '<div style="display:grid;gap:4px">' + notices.map(function (n) {
      return '<div style="font-size:12px;border-bottom:1px solid var(--border,#eee);padding:4px 0" data-ops="subscription-notice"><b>' + escapeHtml(n.kind) + '</b> · ' + escapeHtml(n.status) + ' · due ' + escapeHtml(subDate(n.scheduled_for)) + (n.sent_at ? ' · sent ' + escapeHtml(subDate(n.sent_at)) + (n.to_email ? ' to ' + escapeHtml(n.to_email) : '') : '') + (n.reason ? ' · ' + escapeHtml(n.reason) : '') + (n.subject ? '<div style="color:var(--text-secondary)">' + escapeHtml(n.subject) + '</div>' : '') + '</div>';
    }).join('') + '</div>' : '<p style="margin:0;color:var(--text-secondary);font-size:13px">No reminders on record.</p>') +
    '<h4 style="margin:14px 0 6px">Renewal charges</h4>' +
    (charges.length ? '<div style="display:grid;gap:4px">' + charges.map(function (c) {
      return '<div style="font-size:12px;border-bottom:1px solid var(--border,#eee);padding:4px 0"><b>' + escapeHtml(c.status) + '</b> · attempt ' + escapeHtml(String(c.attempt)) + ' · ' + escapeHtml(subMoney(c.amount_cents, c.currency)) + ' for period ending ' + escapeHtml(subDate(c.period_end)) + (c.attempted_at ? ' · tried ' + escapeHtml(subDate(c.attempted_at)) : '') + (c.failure_reason ? ' · ' + escapeHtml(c.failure_reason) : '') + (c.recovered ? ' · recovered' : '') + '</div>';
    }).join('') + '</div>' : '<p style="margin:0;color:var(--text-secondary);font-size:13px">No charges yet.</p>') +
    '<h4 style="margin:14px 0 6px">Terms accepted</h4>' +
    (terms.length ? '<div style="font-size:12px;color:var(--text-secondary)" data-ops="subscription-terms">' + terms.map(function (t) { return escapeHtml(t.terms_version) + ' accepted ' + escapeHtml(subDate(t.accepted_at)) + ' via ' + escapeHtml(t.accepted_via); }).join('<br>') + '</div>' : '<p style="margin:0;color:var(--text-secondary);font-size:13px">No accepted terms on record.</p>') +
    '</div></div>';
  return html;
}

function subItemsHtml() {
  let rows = '';
  if (!SUB_ITEMS.length) {
    rows = '<p style="margin:0;color:var(--text-secondary)">No recurring items yet. Create or edit an item with a recurring interval (Monthly, Quarterly or Yearly), keep it private, then approve its reminders here before it goes on sale.</p>';
  } else {
    SUB_ITEMS.forEach(function (p) {
      const ok = !!p.subscription_reminders_approved_at;
      rows += '<div style="display:flex;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:6px 0;border-bottom:1px solid var(--border,#eee)" data-ops="subscription-item">' +
        '<div><b>' + escapeHtml(p.name) + '</b> · ' + escapeHtml(p.interval) + ' · ' + escapeHtml(subMoney(p.price_cents, p.currency)) + '</div>' +
        '<div><span style="font-size:12px;color:' + (ok ? 'var(--success,#0f7b3e)' : 'var(--error,#b42318)') + '">' + (ok ? 'Reminders approved' : 'Reminders not approved') + '</span> ' +
        '<button class="btn btn-secondary btn-sm" data-ops="subscription-reminder-preview" onclick="subPreview(\'' + p.id + '\')">Review messages &amp; timing</button></div></div>';
    });
  }
  return '<div class="card" style="margin-top:14px" data-ops="subscription-items"><div class="card-body"><h3 style="margin:0 0 6px">Subscription items &amp; reminders</h3>' +
    '<p style="margin:0 0 8px;font-size:13px;color:var(--text-secondary)">When a recurring item goes on sale, its reminders turn on with it. Before it goes live, review every reminder message and its timing and approve them.</p>' + rows + '</div></div>';
}

function subRetentionHtml() {
  let rows = '';
  (SUB_RETENTION || []).forEach(function (k) {
    rows += '<div style="display:flex;justify-content:space-between;gap:10px;align-items:center;padding:6px 0;border-bottom:1px solid var(--border,#eee)">' +
      '<div><b>' + escapeHtml(k.title) + '</b> <span style="font-size:11px;padding:1px 6px;border-radius:6px;background:#eef1f5">' + escapeHtml(k.status) + '</span>' +
      '<div style="font-size:12px;color:var(--text-secondary)">' + escapeHtml(k.description) + '</div></div>' +
      '<button class="btn btn-secondary btn-sm" data-ops="subscription-retention-toggle" onclick="subRetentionToggle(\'' + k.kind + '\',' + (k.enabled ? 'false' : 'true') + ')">' + (k.enabled ? 'Turn off' : 'Turn on') + '</button></div>';
  });
  return '<div class="card" style="margin-top:14px" data-ops="subscription-retention"><div class="card-body"><h3 style="margin:0 0 6px">Keeping them</h3>' +
    '<p style="margin:0 0 8px;font-size:13px;color:var(--text-secondary)">These start in DRAFT until you turn them on: the first-30-days sequence, the monthly results email, the risk alert for the account owner, and the optional IncentiveSwift gifts at 6 and 12 months.</p>' + rows + '</div></div>';
}

async function subOpenSub(id) {
  try {
    SUB_DETAIL = await API.get('/subscriptions/' + id);
    SUB_OPEN = id;
    subscriptionsRender();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subPause() {
  try { await API.post('/subscriptions/' + SUB_OPEN + '/pause', {}); SUB_MSG = 'Paused. No reminders or charges while paused; the data is kept.'; SUB_DETAIL = await API.get('/subscriptions/' + SUB_OPEN); subscriptionsLoad(); }
  catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subResume() {
  try { await API.post('/subscriptions/' + SUB_OPEN + '/resume', {}); SUB_MSG = 'Resumed.'; SUB_DETAIL = await API.get('/subscriptions/' + SUB_OPEN); subscriptionsLoad(); }
  catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subCancel(immediate) {
  try {
    const r = await API.post('/subscriptions/' + SUB_OPEN + '/cancel', { immediate: !!immediate });
    SUB_MSG = immediate ? 'Canceled now. No further reminders or charges.' : 'Canceled at the end of the paid period. No further reminders or charges.';
    SUB_DETAIL = { subscription: r.subscription, notices: SUB_DETAIL.notices || [], charges: SUB_DETAIL.charges || [], terms_acceptances: SUB_DETAIL.terms_acceptances || [] };
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subRemindersOff() {
  try {
    await API.patch('/subscriptions/' + SUB_OPEN + '/reminders', { reminders_enabled: false, confirm_renewal_off: true });
    SUB_MSG = 'Reminders are off for this subscription.';
    SUB_DETAIL = await API.get('/subscriptions/' + SUB_OPEN);
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subRemindersOn() {
  try {
    await API.patch('/subscriptions/' + SUB_OPEN + '/reminders', { reminders_enabled: true });
    SUB_MSG = 'Reminders are on again.';
    SUB_DETAIL = await API.get('/subscriptions/' + SUB_OPEN);
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subRunDue() {
  try {
    const r = await API.post('/subscriptions/run-due', {});
    const j = r.ran || {};
    SUB_MSG = 'Ran now: ' + (j.notices_sent || 0) + ' reminder(s) sent, ' + (j.charges_succeeded || 0) + ' renewal charge(s) succeeded, ' + (j.charges_failed || 0) + ' failed, ' + (j.notices_skipped || 0) + ' skipped.';
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subPreview(productId) {
  try {
    const r = await API.get('/subscriptions/reminders/preview?product_id=' + productId);
    SUB_PREVIEW = r.preview;
    const p = SUB_PREVIEW;
    let html = '<div class="card" style="margin-top:14px" data-ops="subscription-reminder-preview-panel"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Reminders for ' + escapeHtml(p.product_name) + ' (' + escapeHtml(p.interval) + ' · ' + escapeHtml(p.price_label) + ')</h3>' +
      '<p style="margin:0 0 8px;font-size:13px;color:var(--text-secondary)">' + escapeHtml((p.catalog && p.catalog.service_messages) || '') + '</p>' +
      '<p style="margin:0 0 8px;font-size:13px">' + escapeHtml((p.monthly_rule && p.monthly_rule.monthly_3d_rule) || '') + '</p>' +
      ((p.catalog && p.catalog.items) || []).map(function (it) {
        return '<div style="border-top:1px solid var(--border,#eee);padding:8px 0" data-ops="subscription-preview-message"><b>' + escapeHtml(it.kind) + '</b> — ' + escapeHtml(it.when) + '<div style="font-size:13px;margin-top:4px"><b>' + escapeHtml(it.subject) + '</b></div><pre style="white-space:pre-wrap;font-size:12px;color:var(--text-secondary);margin:4px 0">' + escapeHtml(it.body) + '</pre></div>';
      }).join('') +
      (p.approved_at ? '<p style="color:var(--success,#0f7b3e);font-size:13px">Approved ' + escapeHtml(subDate(p.approved_at)) + ' by ' + escapeHtml(p.approved_by || 'the owner') + '.</p>' : '') +
      '<button class="btn btn-primary" data-ops="subscription-reminder-approve" onclick="subApprove(\'' + productId + '\')">' + (p.approved_at ? 'Approve again (refresh snapshot)' : 'I have read every message — approve these reminders') + '</button>' +
      '<button class="btn btn-secondary" onclick="SUB_PREVIEW=null;subscriptionsRender()">Close</button>' +
      '</div></div>';
    // Place the panel right after the items card by re-rendering into a dedicated container
    let host = document.getElementById('subPreviewHost');
    if (!host) {
      const wrap = document.getElementById('subWrap');
      host = document.createElement('div');
      host.id = 'subPreviewHost';
      wrap.appendChild(host);
    }
    host.innerHTML = html;
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subApprove(productId) {
  try {
    await API.post('/subscriptions/reminders/approve', { product_id: productId, confirm: true });
    SUB_MSG = 'Reminders approved for this item. It can now go on sale.';
    SUB_PREVIEW = null;
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

async function subRetentionToggle(kind, on) {
  try {
    await API.post('/subscriptions/retention/' + kind, { enabled: !!on });
    SUB_MSG = 'Keeping-them item ' + (on ? 'turned on.' : 'back in draft.');
    subscriptionsLoad();
  } catch (e) { SUB_MSG = e.message; subscriptionsRender(); }
}

TAB_RENDERERS['subscriptions'] = subscriptionsShell;
TAB_LOADERS['subscriptions'] = subscriptionsLoad;
