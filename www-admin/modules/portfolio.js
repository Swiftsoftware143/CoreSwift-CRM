/* CoreSwift ADMIN console module: portfolio
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

let TENANT_NAMES = {};

function showTargetsModal(companyId, companyName) {
  showModal('Integration Targets — ' + companyName,
    '<div id="targetsBody" data-ops="portfolio-targets"><div style="text-align:center;padding:20px;color:var(--text-muted)">Loading targets...</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
  loadTargets(companyId);
}

async function loadTargets(companyId) {
  const el = document.getElementById('targetsBody');
  if (!el) return;
  try {
    const data = await API.get('/portfolio/' + companyId + '/targets');
    const targets = (data && data.integration_targets) || [];
    let html = '';
    if (targets.length) {
      html += '<div class="table-wrap"><table><thead><tr><th>Name</th><th>Provider</th><th>Webhook URL</th><th>Key</th><th>Events</th><th></th></tr></thead><tbody>';
      targets.forEach(t => {
        html += '<tr>' +
          '<td>' + escapeHtml(t.name || '—') + '</td>' +
          '<td><span class="badge badge-muted">' + escapeHtml(t.provider || '—') + '</span></td>' +
          '<td style="word-break:break-all">' + escapeHtml(t.webhook_url || '—') + '</td>' +
          '<td>' + (t.has_api_key ? escapeHtml(t.api_key_masked || 'set') : '—') + '</td>' +
          '<td>' + escapeHtml((t.events || []).join(', ') || '—') + '</td>' +
          '<td>' + (t.is_active ? '✅' : '⛔') + '</td>' +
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
      '<div class="form-group"><label>Events (comma separated)</label><input type="text" id="tgEvents" placeholder="contact.created, deal.won"></div>' +
      '<p class="form-hint">Targets receive portfolio sync events for this company only.</p>' +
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
    '<p style="color:var(--text-secondary);margin-bottom:12px">Creates an account, its owner login and the portfolio entry, then <strong>emails the owner a single-use link to choose their password</strong>. ' +
    'If this company is already a portfolio record with no account behind it, this gives that record the account instead of making a second one. ' +
    'Running it again on a company that already has an account only refreshes its details — no second login is created and no email is sent.</p>' +
    '<div class="form-group"><label for="psName">Company name *</label><input type="text" id="psName" data-ops="ps-name"></div>' +
    '<div class="form-group"><label for="psEmail">Owner email *</label><input type="email" id="psEmail" data-ops="ps-email"><div class="form-hint">The single-use link to set their password is emailed here. An address that already signs in to an account cannot be used a second time.</div></div>' +
    '<div class="form-group"><label for="psPlan">Plan</label><select id="psPlan" data-ops="ps-plan"><option value="">Loading plans…</option></select><div class="form-hint">A portfolio company is an owner workspace, so it starts on the top plan. Pick a tier to seat it lower from the start.</div></div>' +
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
    // The empty value means "the top plan": a portfolio company is an OWNER workspace, and an owner
    // row carries the top tier in every app. The server seats exactly this plan (the highest-priced
    // active one) when no tier is named, so the label names it rather than the old "entry plan (free)"
    // that let two live owner workspaces land with no plan at all.
    const byPrice = plans.slice().sort((a, b) => Number(b.price_monthly || 0) - Number(a.price_monthly || 0));
    const top = byPrice[0];
    sel.innerHTML = '<option value="">' + escapeHtml((top ? top.name : 'Top plan') + ' — top plan, the default for a portfolio company') + '</option>' +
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
      head = '<p><strong>' + who + ' already has an account.</strong> Nothing new was created — only its contact details were refreshed, so no set-password link was sent.</p>';
    } else if (emailed) {
      head = '<p><strong>' + who + ' now has an account.</strong> We emailed ' +
        escapeHtml((res && res.email) || email) + ' a single-use link to choose their password (works once, expires in seven days).</p>' +
        '<p>Plan: <strong>' + escapeHtml(planLabel) + '</strong>. They set their password from the link, then sign in at app.coreswiftcrm.com.</p>';
    } else {
      head = '<p><strong>' + who + ' now has an account, but the email did not go out.</strong> The owner has no password yet — ' +
        'they can get a link with &ldquo;Forgot password?&rdquo; on the sign-in page once mail is working.</p>' +
        '<p>Plan: <strong>' + escapeHtml(planLabel) + '</strong> — it is seated already, so the workspace is on that tier as soon as the owner signs in.</p>';
    }
    toast(!synced ? 'Already has an account — details refreshed'
      : (emailed ? 'Account created — set-password link emailed' : 'Account created — email did NOT go out'),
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
TAB_RENDERERS['portfolio'] = () => {
    return pageHeader('Portfolio Companies', 'Every portfolio company on the platform, with cross-app sync',
      '<button class="btn btn-secondary btn-sm" data-ops="portfolio-sync-open" onclick="showPortfolioSyncModal()">🔄 Sync New Company</button>' +
      '<button class="btn btn-primary btn-sm" data-ops="portfolio-company-add" onclick="showAddPortfolioModal()">+ Add Company</button>') +
    '<div id="portfolioTable" data-ops="portfolio-companies"><div class="loading-wrap"><div class="spinner"></div> Loading portfolio companies...</div></div>';
  };

TAB_LOADERS['portfolio'] = async () => {
    const el = document.getElementById('portfolioTable');
    if (!el) return;
    try {
      const data = await API.get('/admin/portfolio-companies');
      const companies = (data && data.portfolio_companies) || [];
      // WHICH OF MY COMPANIES HAS AN ACCOUNT, AND OPEN IT (2026-11-21). This screen listed the
      // company's name, slug and mail but never whether it has a login of its own — so a company
      // whose account was never minted looked exactly like one that has been running for months,
      // and the only way in was to hunt for it on the Users list. The read above already carries the
      // link (`account_tenant_id` / `account_name`), so say it per row and offer the SAME
      // impersonation the Users list uses (15-minute session, server refuses non-operators).
      // `TENANT_NAMES` is the map that names the banner; fill it for the account being opened.
      const rows = companies.map(c => {
        const acctTenant = c && c.account_tenant_id ? String(c.account_tenant_id) : '';
        if (acctTenant) TENANT_NAMES[acctTenant] = String(c.account_name || c.name || '');
        const acctCell = acctTenant
          ? '<span class="badge badge-success">' + escapeHtml(c.account_name || 'has an account') + '</span> ' +
            '<button class="btn btn-ghost btn-xs" data-ops="portfolio-open-account" onclick="crmImpersonate(\'' + escapeHtmlAttr(acctTenant) + '\')">Open account</button>'
          : '<span class="badge badge-muted" title="This company has no login of its own yet — press Sync New Company to mint one.">No account yet</span>';
        return [
          escapeHtml(c.name || '—'),
          escapeHtml(c.slug || '—'),
          escapeHtml(c.email || '—'),
          acctCell,
          c.is_active ? '<span class="badge badge-success">active</span>' : '<span class="badge badge-muted">inactive</span>',
          escapeHtml(c.created_at ? new Date(c.created_at).toLocaleDateString() : '—'),
          `<button class="btn btn-ghost btn-xs" data-ops="portfolio-targets-open" onclick="showTargetsModal('${c.id}','${escapeHtmlAttr(c.name || '')}')">Targets</button>`
        ];
      });
      el.innerHTML = dataTable(['Company','Slug','Email','Account','Status','Created',''], rows,
        'No portfolio companies yet — add one, or run a cross-app sync.');
    } catch(e) {
      el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Portfolio endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    }
  };
