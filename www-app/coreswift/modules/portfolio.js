/* CoreSwift console module: portfolio
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


function showTargetsModal(companyId, companyName) {
  showModal('Integration Targets — ' + companyName,
    '<div id="targetsBody" data-ops="portfolio-targets"><div style="text-align:center;padding:20px;color:var(--text-muted)">Loading targets...</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
  loadTargets(companyId);
}

async function testIntegrationTarget(companyId, targetId, btn) {
  const label = btn ? btn.innerText : '';
  if (btn) { btn.disabled = true; btn.innerText = 'Sending...'; }
  try {
    const d = await API.post('/portfolio/' + companyId + '/targets/' + targetId + '/test', {});
    toast((d && d.detail) ? d.detail : (d && d.delivered ? 'The endpoint answered.' : 'The endpoint did not accept the test.'),
          (d && d.delivered) ? 'success' : 'error');
  } catch (e) {
    toast((e && e.message) ? e.message : 'The test could not be sent', 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.innerText = label || 'Send a test'; }
  }
}

function removeIntegrationTarget(companyId, targetId) {
  confirmThen('Remove this target? The automation behind it stops receiving events for this company.', function () {
    API.del('/portfolio/' + companyId + '/targets/' + targetId)
      .then(function () { toast('Target removed', 'success'); loadTargets(companyId); })
      .catch(function (e) { toast('Could not remove that target: ' + e.message, 'error'); });
  });
}

async function loadTargets(companyId) {
  const el = document.getElementById('targetsBody');
  if (!el) return;
  try {
    const data = await API.get('/portfolio/' + companyId + '/targets');
    const targets = (data && data.integration_targets) || [];
    let html = '';
    if (targets.length) {
      html += '<div class="table-wrap"><table><thead><tr><th>Name</th><th>Provider</th><th>Webhook URL</th><th>Key</th><th>Events</th><th>Active</th><th>Test</th></tr></thead><tbody>';
      targets.forEach(t => {
        html += '<tr>' +
          '<td>' + escapeHtml(t.name || '—') + '</td>' +
          '<td><span class="badge badge-muted">' + escapeHtml(t.provider || '—') + '</span></td>' +
          '<td style="word-break:break-all">' + escapeHtml(t.webhook_url || '—') + '</td>' +
          '<td>' + (t.has_api_key ? escapeHtml(t.api_key_masked || 'set') : '—') + '</td>' +
          '<td>' + escapeHtml((t.events || []).join(', ') || 'everything') + '</td>' +
          '<td>' + (t.is_active ? '✅' : '⛔') + '</td>' +
          '<td style="white-space:nowrap">' +
            '<button class="btn btn-ghost btn-xs" data-ops="portfolio-target-test" onclick="testIntegrationTarget(\'' + companyId + '\',\'' + t.id + '\',this)">Send a test</button> ' +
            '<button class="btn btn-ghost btn-xs" data-ops="portfolio-target-remove" onclick="removeIntegrationTarget(\'' + companyId + '\',\'' + t.id + '\')">Remove</button>' +
          '</td>' +
        '</tr>';
      });
      html += '</tbody></table></div>';
    } else {
      html += '<p style="color:var(--text-secondary);margin-bottom:12px">No integration targets for this portfolio company yet.</p>';
    }
    html += '<div class="card" style="margin-top:16px"><div class="card-header">Add Target</div><div class="card-body">' +
      '<div class="form-group"><label>Name *</label><input type="text" id="tgName" placeholder="e.g. Slack alerts"></div>' +
      '<div class="form-group"><label>Provider</label><select id="tgProvider"><option value="webhook">Webhook</option><option value="n8n">n8n</option><option value="zapier">Zapier</option><option value="slack">Slack</option><option value="generic">Generic</option></select></div>' +
      '<div class="form-group"><label>Webhook URL *</label><input type="url" id="tgUrl" placeholder="https://..."></div>' +
      '<div class="form-group"><label>API Key (optional)</label><input type="password" id="tgKey"></div>' +
      '<div class="form-group"><label>Events (comma separated)</label><input type="text" id="tgEvents" placeholder="portfolio.synced — or leave empty for everything"></div>' +
      '<p class="form-hint"><strong>What arrives, and when:</strong> a <code>portfolio.synced</code> event is posted to this URL each time this company is created, or its name, web address, contact email, description or active state changes. The request carries the company, the action (create or update) and its account id, plus your API key as a Bearer token if you set one. Leave Events empty to receive everything. Press <strong>Send a test</strong> after adding it — a test answers from the endpoint itself, so you are never guessing.</p>' +
      '</div><div class="card-footer"><button class="btn btn-primary btn-sm" data-ops="portfolio-target-add" onclick="addIntegrationTarget(\'' + companyId + '\')">+ Add Target</button></div></div>';
    el.innerHTML = html;
  } catch(e) {
    el.innerHTML = '<p style="color:var(--error)">Failed to load targets: ' + escapeHtml(e.message) + '</p>';
  }
}

async function addIntegrationTarget(companyId) {
  const g = id => { const el = document.getElementById(id); return el ? el.value : ''; };
  const name = g('tgName').trim();
  const provider = g('tgProvider') || 'webhook';
  const webhook_url = g('tgUrl').trim();
  const api_key = g('tgKey').trim();
  const events = g('tgEvents').split(',').map(s => s.trim()).filter(Boolean);
  if (!name || !webhook_url) { toast('Name and webhook URL are required', 'error'); return; }
  const body = { name: name, provider: provider, webhook_url: webhook_url, events: events };
  if (api_key) body.api_key = api_key;
  try {
    await API.post('/portfolio/' + companyId + '/targets', body);
    toast('Integration target added', 'success');
    loadTargets(companyId);
  } catch(e) {
    toast('Add failed: ' + e.message, 'error');
  }
}

function showAddPortfolioModal() {
  showModal('Add Portfolio Company',
    '<div class="form-group"><label>Name *</label><input type="text" id="pcName"></div>' +
    '<div class="form-group"><label>Slug (optional)</label><input type="text" id="pcSlug" placeholder="auto-generated from name"></div>' +
    '<div class="form-group"><label>Email</label><input type="email" id="pcEmail"></div>' +
    '<div class="form-group"><label>Description</label><textarea id="pcDesc" rows="3"></textarea></div>' +
    '<p class="form-hint">Creates the company in your account and broadcasts a create event to every sister app.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="portfolio-company-create" onclick="createPortfolioCompany()">Create</button>');
}

async function createPortfolioCompany() {
  const g = id => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const name = g('pcName');
  if (!name) { toast('Name is required', 'error'); return; }
  const body = { name: name };
  const slug = g('pcSlug'); const email = g('pcEmail'); const desc = g('pcDesc');
  if (slug) body.slug = slug;
  if (email) body.email = email;
  if (desc) body.description = desc;
  try {
    await API.post('/portfolio', body);
    closeModal();
    toast('Portfolio company created', 'success');
    if (TAB_LOADERS['portfolio']) TAB_LOADERS['portfolio']();
  } catch(e) {
    toast('Create failed: ' + e.message, 'error');
  }
}

function showPortfolioSyncModal() {
  showModal('Sync New Company — give a company its own account',
    '<p style="color:var(--text-secondary);margin-bottom:12px">Creates an account, its owner login and the portfolio entry, then <strong>emails the login details and the password to the owner</strong>. ' +
    'If this company is already a portfolio record with no account behind it, this gives that record the account instead of making a second one. ' +
    'Running it again on a company that already has an account only refreshes its details — no second login is created and no email is sent.</p>' +
    '<div class="form-group"><label for="psName">Company name *</label><input type="text" id="psName" data-ops="ps-name"></div>' +
    '<div class="form-group"><label for="psEmail">Owner email *</label><input type="email" id="psEmail" data-ops="ps-email"><div class="form-hint">The login and its password are emailed here. An address that already signs in to an account cannot be used a second time.</div></div>' +
    '<div class="form-group"><label for="psPlan">Plan</label><select id="psPlan" data-ops="ps-plan"><option value="">Loading plans…</option></select><div class="form-hint">The entry plan is the free plan every self-serve signup gets. Pick a tier to seat the account on it from the start.</div></div>' +
    '<div class="form-group"><label for="psDesc">Description</label><textarea id="psDesc" rows="3"></textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" data-ops="portfolio-sync" onclick="runPortfolioSync()">Run Sync</button>');
  loadPortfolioSyncPlans();
}

// The picker reads the app's own ACTIVE tier list (GET /api/billing/plans) — the same list the
// customer's plan screens use — so a tier offered here is a tier the app really sells. The empty
// value means "seat the entry plan", which the server resolves to the platform default (free).
// PS_PLAN_INFO keeps the NAME of each tier: the sync reply reports the seated tier by its SLUG
// (`res.plan`), and a slug is jargon in a confirmation an operator reads ("Plan: agency").
const PS_PLAN_INFO = {};
async function loadPortfolioSyncPlans() {
  const sel = document.getElementById('psPlan');
  if (!sel) return;
  try {
    const plans = famList(await API.get('/billing/plans'), 'plans');
    plans.forEach(p => { PS_PLAN_INFO[String(p.slug)] = p; });
    const free = plans.find(p => Number(p.price_monthly || 0) === 0);
    sel.innerHTML = '<option value="">' + escapeHtml((free ? free.name : 'Entry plan') + ' — free') + '</option>' +
      plans.map(p => {
        const price = Number(p.price_monthly || 0);
        const label = p.name + (price > 0 ? ' — $' + price.toFixed(0) + '/mo' : ' — free');
        return '<option value="' + escapeHtmlAttr(p.slug) + '">' + escapeHtml(label) + '</option>';
      }).join('');
  } catch (e) {
    sel.innerHTML = '<option value="">(plans could not be listed: ' + escapeHtml(e.message) + ')</option>';
  }
}

async function runPortfolioSync() {
  const g = id => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const name = g('psName'); const email = g('psEmail'); const desc = g('psDesc'); const plan = g('psPlan');
  if (!email) { toast('Owner email is required', 'error'); return; }
  const body = { name: name || 'Company', email: email, description: desc };
  if (plan) body.plan_slug = plan;
  try {
    const res = await API.post('/admin/portfolio-sync', body);
    closeModal();
    const synced = !!(res && res.status === 'synced');
    const emailed = !!(res && res.credentials_emailed);
    const who = escapeHtml((res && res.name) || name);
    // The reply names the seated tier by SLUG; show the tier's own NAME (and its price) the way the
    // picker showed it. An unknown slug still reads as a capitalised word, never lowercase jargon.
    const planSlug = String((res && res.plan) || 'free');
    const planRow = PS_PLAN_INFO[planSlug];
    const planLabel = planRow
      ? String(planRow.name || planSlug) + (Number(planRow.price_monthly || 0) > 0 ? ' — $' + Number(planRow.price_monthly).toFixed(0) + '/mo' : '')
      : (planSlug ? planSlug.charAt(0).toUpperCase() + planSlug.slice(1) : 'Free');
    let head;
    if (!synced) {
      head = '<p><strong>' + who + ' already has an account.</strong> Nothing new was created — only its contact details were refreshed, so no password email was sent.</p>';
    } else if (emailed) {
      head = '<p><strong>' + who + ' now has an account.</strong> The login details and the password were emailed to ' +
        escapeHtml((res && res.email) || email) + '.</p>' +
        '<p>Plan: <strong>' + escapeHtml(planLabel) + '</strong>. They sign in at app.coreswiftcrm.com and can change the password in Settings.</p>';
    } else {
      head = '<p><strong>' + who + ' now has an account, but the email did not go out.</strong> The owner has no password yet — ' +
        'they can set one with &ldquo;Forgot password?&rdquo; on the sign-in page, or run this again once mail is working.</p>' +
        '<p>Plan: <strong>' + escapeHtml(planLabel) + '</strong> — it is seated already, so the account is on that tier as soon as the owner signs in.</p>';
    }
    toast(!synced ? 'Already has an account — details refreshed'
      : (emailed ? 'Account created — login emailed' : 'Account created — email did NOT go out'),
      synced && !emailed ? 'error' : 'success');
    showModal('Sync Result', head +
      '<details style="margin-top:12px"><summary style="cursor:pointer;color:var(--text-secondary)">Technical detail</summary>' +
      '<pre style="white-space:pre-wrap;font-size:.8rem;margin-top:8px">' + escapeHtml(JSON.stringify(res, null, 2)) + '</pre></details>',
      '<button class="btn btn-primary" onclick="closeModal()">Close</button>');
    if (TAB_LOADERS['portfolio']) TAB_LOADERS['portfolio']();
  } catch(e) {
    toast('Sync failed: ' + e.message, 'error');
  }
}

/* Open a portfolio company's own account, from the Portfolio screen (David, 2026-11-21).
   Same impersonation call the business switcher uses; the difference is WHO you are opening — a
   portfolio company, chosen from the list that exists for them, rather than hunted for among
   customers. */
async function pfImpersonate(accountTenantId, name) {
  if (!accountTenantId) { toast('This company has no account yet.', 'error'); return; }
  try {
    const d = await API.post('/admin/impersonate', { tenant_id: accountTenantId });
    const tok = (d && (d.impersonation_token || d.access_token)) || '';
    if (!tok) throw new Error('No token returned');
    STATE.token = tok;
  csSyncSessionCookie(tok);
    localStorage.setItem('crm_token', tok);
    localStorage.removeItem('crm_workspace');
    try { localStorage.setItem('crm_impersonating', name || 'portfolio company'); } catch (e) {}
    window.location.reload();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not open that company', 'error');
  }
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['portfolio'] = () => {
    return pageHeader('Portfolio Companies', 'Every portfolio company on the platform, with cross-app sync',
      '<button class="btn btn-secondary btn-sm" data-ops="portfolio-sync-open" onclick="showPortfolioSyncModal()">🔄 Sync New Company</button>' +
      '<button class="btn btn-primary btn-sm" data-ops="portfolio-company-add" onclick="showAddPortfolioModal()">+ Add Company</button>') +
    '<div id="portfolioTable" data-ops="portfolio-companies"><div class="loading-wrap"><div class="spinner"></div> Loading portfolio companies...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['portfolio'] = async () => {
    const el = document.getElementById('portfolioTable');
    if (!el) return;
    try {
      const data = await API.get('/admin/portfolio-companies');
      const companies = (data && data.portfolio_companies) || [];
      // PORTFOLIO COMPANIES ARE OPENED FROM HERE (David, 2026-11-21). They were mixed into the Users
      // list, so finding one meant scrolling past every customer — and this screen, the one that
      // exists for them, offered no way in. The Open button impersonates the company's OWN account
      // (account_tenant_id, not the owner's tenant that every portfolio row shares).
      const rows = companies.map(c => {
        const openable = !!c.account_tenant_id;
        return [
        escapeHtml(c.name || '—'),
        escapeHtml(c.slug || '—'),
        escapeHtml(c.email || '—'),
        c.plan
          ? '<span class="badge badge-primary" title="The plan this company&#39;s own account is on">' + escapeHtml(c.plan) + '</span>'
          : '<span style="color:var(--text-muted)">—</span>',
        c.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">inactive</span>',
        escapeHtml(c.created_at ? new Date(c.created_at).toLocaleDateString() : '—'),
        (openable
          ? `<button class="btn btn-primary btn-xs" data-ops="portfolio-open" onclick="pfImpersonate('${c.account_tenant_id}','${escapeHtmlAttr(c.name || '')}')">Open</button> `
          : `<button class="btn btn-ghost btn-xs" disabled title="This company has no account yet">No account</button> `) +
        `<button class="btn btn-ghost btn-xs" data-ops="portfolio-targets-open" onclick="showTargetsModal('${c.id}','${escapeHtmlAttr(c.name || '')}')">Targets</button>`
        ];
      });
      el.innerHTML = dataTable(['Company','Slug','Email','Plan','Status','Created',''], rows,
        'No portfolio companies yet — add one, or run a cross-app sync.');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('the portfolio'))}</p></div></div>`;
    }
  };
