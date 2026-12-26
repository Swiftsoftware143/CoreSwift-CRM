/* CoreSwift console module: agency
 *
 * The SwiftImpact Solutions agency roster (kanban t_000d7e38, Muse bus 9566/9571/9572/9574).
 * Lives INSIDE the signed-in SwiftImpact account only — the server refuses every other workspace
 * (tenants.is_agency), and the nav hides this line for them too. Separate from Portfolio
 * Companies (portfolio sync): this is the agency's own CLIENT list.
 *
 * Each client maps onto one CoreSwift company + contact in this account (found or created by the
 * server — saving twice never duplicates them); access_email is the client's own analytics-only
 * login address. A client signed in there sees the read-only analytics dashboard only
 * (window.csAgencyClientBoot).
 */

const AGENCY = { items: [], busy: false };

function agencyShell() {
  return pageHeader('Agency', 'Your agency clients — each one maps to a company and a contact in this account',
    '<button class="btn btn-primary btn-sm" data-ops="agency-add" onclick="agencyOpenForm()">＋ Add client</button>') +
    '<div id="agencyWrap" data-ops="agency-clients"><div class="loading-wrap"><div class="spinner"></div> Loading clients…</div></div>';
}

async function agencyLoad() {
  const wrap = document.getElementById('agencyWrap');
  if (!wrap) return;
  try {
    const d = await API.get('/agency/clients');
    AGENCY.items = (d && Array.isArray(d.clients)) ? d.clients : [];
    agencyRender();
  } catch (e) {
    wrap.innerHTML = card('Agency clients',
      '<p style="color:var(--text-secondary);margin:0">' +
      escapeHtml((e && e.message) ? e.message : readFailed('your agency clients')) + '</p>');
  }
}

function agencyRender() {
  const wrap = document.getElementById('agencyWrap');
  if (!wrap) return;
  if (!AGENCY.items.length) {
    wrap.innerHTML = card('No clients yet',
      '<p style="color:var(--text-secondary);margin:0 0 10px">Add your first client: its business and contact become one company and one contact on this account, and its access email can sign in to its own analytics dashboard.</p>' +
      '<button class="btn btn-primary btn-sm" data-ops="agency-add-empty" onclick="agencyOpenForm()">＋ Add client</button>');
    return;
  }
  let rows = '<div class="table-wrap"><table><thead><tr><th>Business</th><th>Website</th><th>Contact</th><th>Phone</th><th>Email</th><th>Analytics login</th><th></th></tr></thead><tbody>';
  AGENCY.items.forEach(c => {
    const login = c.access_email
      ? escapeHtml(c.access_email) + (c.has_access_login ? ' <span class="badge badge-success">login set</span>' : ' <span class="badge badge-muted">not invited</span>')
      : '<span style="color:var(--text-muted)">—</span>';
    const web = c.website
      ? '<a href="' + escapeHtmlAttr(c.website) + '" target="_blank" rel="noopener noreferrer">' + escapeHtml(c.website) + '</a>'
      : '—';
    rows += '<tr data-agency-row="' + escapeHtmlAttr(c.id) + '">' +
      '<td><strong>' + escapeHtml(c.business) + '</strong>' + (c.status && c.status !== 'active' ? ' <span class="badge badge-muted">' + escapeHtml(c.status) + '</span>' : '') + '</td>' +
      '<td style="word-break:break-all">' + web + '</td>' +
      '<td>' + escapeHtml(c.contact || '—') + '</td>' +
      '<td>' + escapeHtml(c.phone || '—') + '</td>' +
      '<td>' + escapeHtml(c.email || '—') + '</td>' +
      '<td>' + login + '</td>' +
      '<td><div style="display:flex;flex-wrap:wrap;gap:4px">' +
        '<button class="btn btn-ghost btn-xs" data-ops="agency-edit" onclick="agencyOpenForm(\'' + c.id + '\')">Edit</button>' +
        '<button class="btn btn-ghost btn-xs" data-ops="agency-access" onclick="agencySendLogin(\'' + c.id + '\',this)">Send login</button>' +
        '<button class="btn btn-ghost btn-xs" data-ops="agency-archive" onclick="agencyArchive(\'' + c.id + '\')">Archive</button>' +
      '</div></td></tr>';
  });
  rows += '</tbody></table></div>';
  wrap.innerHTML = card('Clients (' + AGENCY.items.length + ')', rows) +
    '<p class="config-desc" style="margin-top:10px">Saving a client finds or creates the one matching company and contact in this account — it never makes a second entry. A client\'s analytics login is read-only: it opens only that client\'s analytics dashboard.</p>';
}

function agencyOpenForm(id) {
  const c = id ? AGENCY.items.filter(function (x) { return x.id === id; })[0] : null;
  const v = function (k) { return c && c[k] != null ? String(c[k]) : ''; };
  const fields = [
    ['agBusiness', 'Business name', v('business'), true],
    ['agWebsite', 'Website', v('website'), false],
    ['agContact', 'Contact person', v('contact'), false],
    ['agPhone', 'Phone', v('phone'), false],
    ['agEmail', 'Business email', v('email'), false],
    ['agAccessEmail', 'Access email (their analytics sign-in)', v('access_email'), false]
  ].map(function (f) {
    return '<div class="form-group"><label for="' + f[0] + '">' + escapeHtml(f[1]) + '</label>' +
      '<input type="text" id="' + f[0] + '" value="' + escapeHtmlAttr(f[2]) + '"' + (f[3] ? ' required' : '') + '></div>';
  }).join('');
  showModal(c ? 'Edit client' : 'Add client',
    '<div data-ops="agency-form">' + fields +
    '<p class="form-hint">The contact person\'s email is separate from the access email. The access email is the read-only analytics sign-in we create for the client — it never replaces the contact\'s address.</p>' +
    '<div id="agFormErr" style="color:var(--error);font-size:.82rem"></div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="agency-save" onclick="agencySave(\'' + (id || '') + '\',this)">Save client</button>', true);
}

function agencyVal(id) {
  const el = document.getElementById(id);
  return el ? el.value : '';
}

async function agencySave(id, btn) {
  if (AGENCY.busy) return;
  const err = document.getElementById('agFormErr');
  const body = {
    business: agencyVal('agBusiness'),
    website: agencyVal('agWebsite'),
    contact: agencyVal('agContact'),
    phone: agencyVal('agPhone'),
    email: agencyVal('agEmail'),
    access_email: agencyVal('agAccessEmail')
  };
  if (!body.business.trim()) { if (err) err.textContent = 'Business name is required.'; return; }
  AGENCY.busy = true;
  if (btn) btn.disabled = true;
  try {
    if (id) await API.put('/agency/clients/' + id, body);
    else await API.post('/agency/clients', body);
    toast('Client saved', 'success');
    closeModal();
    await agencyLoad();
  } catch (e) {
    if (err) err.textContent = (e && e.message) ? e.message : 'The client could not be saved.';
    else toast((e && e.message) ? e.message : 'The client could not be saved.', 'error');
  } finally {
    AGENCY.busy = false;
    if (btn) btn.disabled = false;
  }
}

async function agencySendLogin(id, btn) {
  const c = AGENCY.items.filter(function (x) { return x.id === id; })[0];
  if (!c) return;
  if (!c.access_email) {
    toast('Add an access email first (Edit), then send the analytics login.', 'error');
    return;
  }
  if (btn) btn.disabled = true;
  try {
    const d = await API.post('/agency/clients/' + id + '/access', {});
    const email = (d && d.access_email) || c.access_email;
    if (d && d.link) {
      showModal('Analytics login link',
        '<div data-ops="agency-access-link"><p style="margin:0 0 10px">A read-only analytics login was created for <strong>' + escapeHtml(email) + '</strong>. The sign-in link could not be emailed automatically — send this single-use link to the client:</p>' +
        '<p style="word-break:break-all"><a href="' + escapeHtmlAttr(d.link) + '" target="_blank" rel="noopener noreferrer">' + escapeHtml(d.link) + '</a></p></div>',
        '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
    } else {
      toast('Analytics login ready — sign-in link emailed to ' + email, 'success');
    }
    await agencyLoad();
  } catch (e) {
    toast((e && e.message) ? e.message : 'The analytics login could not be created.', 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

function agencyArchive(id) {
  const c = AGENCY.items.filter(function (x) { return x.id === id; })[0];
  const name = c ? c.business : 'this client';
  confirmThen('Archive ' + name + '? Its analytics login stops working immediately. The company and contact stay in this account.', function () {
    API.del('/agency/clients/' + id)
      .then(function () { toast('Client archived', 'success'); agencyLoad(); })
      .catch(function (e) { toast((e && e.message) ? e.message : 'Could not archive that client.', 'error'); });
  });
}

TAB_RENDERERS['agency'] = agencyShell;
TAB_LOADERS['agency'] = agencyLoad;

/* The client's analytics-ONLY dashboard (role `client_analytics`). showApp() hands over to this
 * instead of the workspace console: one sidebar-less screen reading GET /api/agency/client/analytics
 * (the ONLY data route the server admits for that role) plus Sign out. Every client gets it —
 * there is no toggle that leaves a client without analytics. */
window.csAgencyClientBoot = async function () {
  var side = document.getElementById('sidebar');
  if (side) side.style.display = 'none';
  var title = document.getElementById('pageTitle');
  if (title) title.textContent = 'Analytics';
  var main = document.getElementById('mainContent');
  if (!main) return;
  main.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading your analytics…</div>';
  try {
    var d = await API.get('/agency/client/analytics');
    var c = (d && d.client) || {};
    var a = (d && d.analytics) || {};
    var deals = a.deals || {};
    var money = '$' + Number(deals.won_value || 0).toLocaleString('en-US', { minimumFractionDigits: 0, maximumFractionDigits: 2 });
    var html = pageHeader('Analytics', escapeHtml(c.business || 'Your business'),
      '<button class="btn btn-secondary btn-sm" onclick="logout()">Sign out</button>');
    html += '<p class="config-desc" style="margin:-6px 0 14px">Read-only dashboard for <strong>' + escapeHtml(c.business || 'your business') + '</strong>. It shows only your own numbers.</p>';
    html += '<div class="stats-grid">' +
      '<div class="stat-card accent"><div class="stat-value">' + escapeHtml(String(a.contacts || 0)) + '</div><div class="stat-label">Contacts</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + escapeHtml(String(deals.open || 0)) + '</div><div class="stat-label">Open deals</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + escapeHtml(String(deals.won || 0)) + '</div><div class="stat-label">Won deals</div></div>' +
      '<div class="stat-card"><div class="stat-value">' + escapeHtml(money) + '</div><div class="stat-label">Won value</div></div>' +
      '</div>';
    html += card('Your details', '<p style="margin:0;color:var(--text-secondary)">' +
      '<strong>Business:</strong> ' + escapeHtml(c.business || '—') + '<br>' +
      '<strong>Website:</strong> ' + escapeHtml(c.website || '—') + '<br>' +
      '<strong>Contact:</strong> ' + escapeHtml(c.contact || '—') + '<br>' +
      '<strong>Phone:</strong> ' + escapeHtml(c.phone || '—') + '<br>' +
      '<strong>Email:</strong> ' + escapeHtml(c.email || '—') + '</p>');
    main.innerHTML = html;
  } catch (e) {
    main.innerHTML = card('Analytics', '<p style="color:var(--text-secondary);margin:0">' +
      escapeHtml((e && e.message) ? e.message : readFailed('your analytics')) + '</p>' +
      '<p style="margin-top:12px"><button class="btn btn-secondary btn-sm" onclick="logout()">Sign out</button></p>');
  }
};
