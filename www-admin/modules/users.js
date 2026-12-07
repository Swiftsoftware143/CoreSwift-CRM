/* CoreSwift ADMIN console module: users
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// The Users row used to carry an Edit button with no handler at all — a control that silently did
// nothing (David's rule: worse than no control). This binary has NO user-update route (GET
// /api/admin/users is its only admin user endpoint), so the row's useful, WORKING action is the
// fleet-wide remedy for "the customer never got in": the app's own reset mail.
// POST /api/auth/forgot-password mints a one-hour token and sends the `password_reset` template
// through the same sender the login page uses; the operator gets the server's own sentence back,
// and an address that could never receive mail is refused by the same boundary check as signup.
async function adminSendReset(btn) {
  const email = (btn && btn.dataset && btn.dataset.email) || '';
  if (!email) { toast('That account has no address to send a reset link to.', 'error'); return; }
  if (!confirm('Send a one-hour password-reset link to ' + email + '?')) return;
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Sending…';
  try {
    const r = await API.post('/auth/forgot-password', { email: email });
    const msg = (r && (r.message || r.detail)) || 'If that email is registered, a reset link has been sent.';
    toast(msg, 'success');
  } catch (e) {
    toast('The reset could not be sent: ' + ((e && e.message) || e), 'error');
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
}

// DELETE MEANS DELETE (kanban t_d7474aee). The admin Users screen had no way to remove an account at
// all: an operator could take someone out of a routing pool and the account row stayed for ever. This
// deletes the row outright. The server's own answer decides what the operator is told — `deleted`
// means the row is gone, and a `deactivated` answer carries the reason the record was kept — and the
// list is then re-read from the server so the screen can never show a person who is gone.
async function adminDeleteUser(btn) {
  const id = (btn && btn.dataset && btn.dataset.id) || '';
  const name = (btn && btn.dataset && btn.dataset.name) || 'this person';
  const email = (btn && btn.dataset && btn.dataset.email) || '';
  if (!id) { toast('That row has no id, so it cannot be deleted.', 'error'); return; }
  const who = email ? (name + ' (' + email + ')') : name;
  if (!confirm('Delete ' + who + ' permanently?\n\n' +
      'The account is removed from the database. Their invoices, deals and message history stay, ' +
      'and anything they owned is left unassigned. This cannot be undone.')) return;
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Deleting…';
  try {
    const r = await API.del('/admin/users/' + encodeURIComponent(id));
    if (r && r.deleted) toast('Deleted ' + who, 'success');
    else if (r && r.deactivated) toast('Deactivated — ' + (r.reason || 'the record is kept'), 'success');
    else toast((r && r.message) || 'The account was deleted.', 'success');
  } catch (e) {
    toast('Delete failed: ' + planGateText(e), 'error');
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
  if (typeof window._usersReload === 'function') await window._usersReload();
}

// ── Tenants: the platform-wide list + the bulk retire write (kanban t_ac2fe688) ──────────────
// The list is the same platform-gated read the plan pickers already use (GET /api/admin/tenants).
// Selection is a per-row checkbox plus a select-all header; the ONE write is
// POST /api/admin/tenants/bulk-delete, which answers PER ID — a row the backend refuses (the
// workspace you are signed in as, a portfolio company) keeps its reason on screen instead of
// vanishing behind a generic failure.
//
// The workspace's OWN owner, for this Tenants list (kanban t_25836872). The API answers the value
// under BOTH `email` (the field this endpoint has always carried) and `owner_email` (the fleet-wide
// spelling FunnelSwift / WorkflowSwift / missedcallrespondr / ADASwift now use, so one operator tool
// reads all the lists). This cell makes the empty case HONEST instead of a bare dash: an account
// with no user row reads "no user" — six of the sixteen live rows are portfolio/copy rows and are
// genuinely unidentified, and inventing an owner for them would be worse than saying so.
//
// An owner address NO customer can hold is badged `probe`, in two arms, because the fleet's own
// machine-minted probe domains are NOT reserved TLDs and would otherwise sit in the operator's list
// looking like unrecognised signups — `probe-canary-a@swiftsoftware.dev` (the nightly tenancy canary)
// did exactly that here:
//   * the reserved TLDs (RFC 2606/6761: .invalid/.example/.test/.local, plus example.com/.net/.org);
//   * the fleet's own probe/tooling domains (`swiftsoftware.dev`, `sw.dev`, `local.<app>`, and
//     `maxxspace.com` — the fleet's mail.tm probe inbox: `probe-arm…@maxxspace.com` is minted as an
//     account owner address by the tag-provision probe, and IncentiveSwift already carried the arm).
// `swiftsoftware.com` is deliberately NOT listed: it is a real, routable domain and the operator's
// own address lives there.
//
// kanban t_a9027732: the fleet arm above shipped WITHOUT `maxxspace.com`, so a tag-provision probe
// landing here would have rendered as an ordinary customer in this very list. Latent today (0 live
// rows of that shape in this app); closed before the next probe lands.
const RESERVED_OWNER_RE = /@(?:[^@]*\.)?(?:invalid|example|test|local)$|@(?:[^@]*\.)?example\.(?:com|net|org)$/i;
const FLEET_PROBE_OWNER_RE = /@(?:[^@]*\.)?(?:swiftsoftware\.(?:dev|local)|sw\.dev|maxxspace\.com)$|@local\.(?:funnelswift|coreswift|adaswift|incentiveswift|workflowswift|missedcallrespondr|multidirectory)$/i;
function isProbeOwner(addr) {
  const a = String(addr || '');
  return RESERVED_OWNER_RE.test(a) || FLEET_PROBE_OWNER_RE.test(a);
}
TAB_RENDERERS['users'] = () => {
    // SEARCH + PAGING (2026-11-25): this screen used to fetch one fixed page of 50 rows and say
    // nothing about the rest, so on a platform with hundreds of people a specific person could
    // not be found at all. The read behind it takes `q` (name, email, workspace) and `page`, and
    // answers the filtered total, so the panel now says how many it is showing and can walk the
    // list.
    return pageHeader('Users', 'Every person on the platform and the workspace they belong to — search by name, email or workspace') +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-bottom:12px">' +
      '<input class="input" id="usersSearch" type="search" placeholder="Search a person, email or workspace" aria-label="Search users" style="max-width:340px">' +
      '<button class="btn btn-secondary btn-sm" data-ops="users-search">Search</button>' +
      '<button class="btn btn-ghost btn-sm" data-ops="users-search-clear">Clear</button>' +
      '<label style="display:inline-flex;align-items:center;gap:6px;font-size:13px"><input type="checkbox" id="usersShowPortfolio"> Include portfolio companies</label>' +
      // PROBE SEATS ARE NOT PEOPLE (2026-11-30). The workspace list hides deliberate test
      // workspaces and says so; this list drew them as real owners, because the server's own
      // truth (`tenants.probe_harness`) never reached it. The API now sends `is_probe` and hides
      // them by default, so the operator's people list is the customer list — this box brings
      // them back instead of leaving them invisible with no way to look.
      '<label style="display:inline-flex;align-items:center;gap:6px;font-size:13px"><input type="checkbox" id="usersShowProbes"> Show test/probe seats</label>' +
      '<span id="usersCount" style="font-size:13px;color:var(--text-secondary)"></span>' +
    '</div>' +
    '<div id="usersTable"><div class="loading-wrap"><div class="spinner"></div> Loading users...</div></div>' +
    '<div style="display:flex;gap:8px;margin-top:12px">' +
      '<button class="btn btn-outline btn-sm" id="usersPrev" data-ops="users-prev" disabled>← Previous</button>' +
      '<button class="btn btn-outline btn-sm" id="usersNext" data-ops="users-next" disabled>Next →</button>' +
    '</div>';
  };

TAB_LOADERS['users'] = async () => {
    const usersTableEl = document.getElementById('usersTable');
    if (!usersTableEl) return;
    // Paging state lives on the window so re-entering the tab keeps the last search (and the
    // renderer is rebuilt, so the input has to be re-seeded with it).
    const st = window._usersState = window._usersState || { page: 1, q: '', portfolio: false, probes: false };
    const searchEl = document.getElementById('usersSearch');
    if (searchEl && searchEl.value !== st.q) searchEl.value = st.q;
    const pfEl = document.getElementById('usersShowPortfolio');
    if (pfEl) pfEl.checked = !!st.portfolio;
    const probeEl = document.getElementById('usersShowProbes');
    if (probeEl) probeEl.checked = !!st.probes;

    const runSearch = () => {
      st.q = searchEl ? String(searchEl.value || '').trim() : '';
      st.page = 1;
      loadUsers();
    };
    const loadUsers = async () => {
      try {
        // GET /api/users was never registered (404). People across ALL tenants live next to the
        // tenant list under the platform-admin gate: GET /api/admin/users -> {users, count, page,
        // per_page}. `q` filters by name, email or workspace and `count` is the FILTERED total, so
        // the panel can say what it is showing instead of silently truncating at one page.
        const params = new URLSearchParams({ per_page: '50', page: String(st.page) });
        if (st.q) params.set('q', st.q);
        if (st.portfolio) params.set('include_portfolio', 'true');
        if (st.probes) params.set('include_probe', 'true');
        const uRes = await API.get('/admin/users?' + params.toString());
        const users = Array.isArray(uRes) ? uRes : (uRes.users || []);
        const total = (uRes && typeof uRes.count === 'number') ? uRes.count : users.length;
        let rows = [];
        // The signed-in operator's own id: their row's Delete is disabled rather than offering an
        // action the server will refuse (a self-delete is a lockout, never a cleanup).
        const selfId = String((STATE.user && STATE.user.id) || '');
        if (Array.isArray(users)) {
          rows = users.map(u => {
            const isOwner = String(u.role || '').toLowerCase() === 'owner';
            const isSelf = selfId && String(u.id) === selfId;
            // DELETE MEANS DELETE (kanban t_d7474aee). This screen had no way to remove an account at
            // all, so a person taken out of a routing pool stayed in the database for ever. The
            // control is offered per row and the SERVER decides: self (400), a workspace owner (403)
            // and the last admin (400) are refused with their own sentence, and the button is
            // disabled up front where the refusal is already known, so an operator is told why
            // instead of discovering it after a confirm.
            const delBtn = isSelf
              ? '<button class="btn btn-ghost btn-xs" disabled title="You cannot delete the account you are signed in as.">Delete</button>'
              : isOwner
                ? '<button class="btn btn-ghost btn-xs" disabled title="The workspace owner cannot be deleted — transfer ownership first.">Delete</button>'
                : `<button class="btn btn-ghost btn-xs" data-ops="user-delete" data-id="${escapeHtmlAttr(u.id || '')}" data-name="${escapeHtmlAttr(u.name || '')}" data-email="${escapeHtmlAttr(u.email || '')}" onclick="adminDeleteUser(this)">Delete</button>`;
            return [
              escapeHtml(u.name || '—'),
              escapeHtml(u.email || '—') + ((u.is_probe || isProbeOwner(u.email))
                ? ' <span class="badge badge-warning" title="a deliberate test/probe workspace — a harness artifact, not a person">probe</span>'
                : '') + (u.password_undelivered
                ? ' <span class="badge badge-warning" title="This seat\'s password email never went out, so the person has no way in until somebody sends them a reset. Use Send reset on this row.">never got the login email</span>'
                : ''),
              `<span class="badge ${u.role==='agency_admin'?'badge-primary':'badge-muted'}">${escapeHtml(roleLabel(u.role))}</span>` +
                (u.tenant_name ? ` <span style="font-size:12px;color:var(--text-secondary)">${escapeHtml(u.tenant_name)}</span>` : ''),
              // THE PLAN THE WORKSPACE PAYS FOR (2026-12-07). The server has resolved each row's
              // active tier since the list was rewritten (plan_slug / plan_name), but this table
              // never painted it — so the operator had to open Billing & Plans and pick a workspace
              // one at a time to answer "what plan is this customer on?". The cell reads the row's
              // own values; a workspace with no active plan row says so instead of printing a
              // guessed "Free".
              (u.plan_name || u.plan_slug)
                ? `<span class="badge badge-muted" title="The plan this workspace is on">${escapeHtml(u.plan_name || u.plan_slug)}</span>`
                : '<span style="color:var(--text-muted)" title="No active plan row: every registered module is granted until a plan is assigned">no plan row</span>',
              escapeHtml(u.created_at ? new Date(u.created_at).toLocaleDateString() : '—'),
              (u.email && !u.is_probe && !isProbeOwner(u.email)
                ? `<button class="btn btn-ghost btn-xs" data-ops="user-send-reset" data-email="${escapeHtmlAttr(u.email)}" onclick="adminSendReset(this)">Send reset</button>`
                : '—'),
              delBtn
            ];
          });
        }
        if (!rows.length && st.q) {
          // A search that matched nobody is not "no data yet" — say what was searched.
          usersTableEl.innerHTML = `<div class="card"><div class="card-body"><div class="empty-state">
            <div class="empty-icon">🔍</div>
            <h3>No person matches “${escapeHtml(st.q)}”</h3>
            <p>Check the spelling, or press Clear to see everyone again.</p>
          </div></div></div>`;
        } else {
          usersTableEl.innerHTML = dataTable(
            ['Name','Email','Role / workspace','Plan','Created','',''], rows,
            'No users yet.'
          );
        }
        const countEl = document.getElementById('usersCount');
        if (countEl) {
          countEl.textContent = total === 0
            ? 'Nothing to show'
            : `Showing ${users.length} of ${total}${st.q ? ' matching' : ''} — page ${st.page}`;
        }
        const prevEl = document.getElementById('usersPrev');
        if (prevEl) prevEl.disabled = st.page <= 1;
        const nextEl = document.getElementById('usersNext');
        if (nextEl) nextEl.disabled = st.page * 50 >= total;
      } catch(e) {
        usersTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Users endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
      }
    };

    // Wire the controls every time the tab is opened (the renderer rebuilds them).
    const btnSearch = document.querySelector('[data-ops="users-search"]');
    if (btnSearch) btnSearch.onclick = runSearch;
    const btnClear = document.querySelector('[data-ops="users-search-clear"]');
    if (btnClear) btnClear.onclick = () => { if (searchEl) searchEl.value = ''; st.q = ''; st.page = 1; loadUsers(); };
    if (searchEl) searchEl.onkeydown = (e) => { if (e.key === 'Enter') { e.preventDefault(); runSearch(); } };
    if (pfEl) pfEl.onchange = () => { st.portfolio = !!pfEl.checked; st.page = 1; loadUsers(); };
    if (probeEl) probeEl.onchange = () => { st.probes = !!probeEl.checked; st.page = 1; loadUsers(); };
    const prevEl = document.getElementById('usersPrev');
    if (prevEl) prevEl.onclick = () => { if (st.page > 1) { st.page -= 1; loadUsers(); } };
    const nextEl = document.getElementById('usersNext');
    if (nextEl) nextEl.onclick = () => { st.page += 1; loadUsers(); };
    // A delete must re-read the list from the server, never patch the row out locally: the API's
    // answer is the only proof the row is gone (`adminDeleteUser` calls this).
    window._usersReload = loadUsers;
    await loadUsers();
  };
