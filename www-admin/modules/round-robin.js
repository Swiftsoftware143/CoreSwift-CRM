/* CoreSwift ADMIN console module: round-robin
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ========== ASYNC TAB LOADERS (fetch real data) ==========
// ========== ROUND ROBIN (drives /api/round-robin — src/round_robin) ==========
// The admin console shipped a hard-coded stub for this whole feature while the API served it (the
// tenant shell, www-app/coreswift, already drove the same routes). Wire the tab to the real
// teams / members / assignments surface. Every value rendered comes from the API, never a local guess.
let RR_TEAMS = [];
function rrErr(what, e, retry) {
  const m = (e && e.message) ? e.message : String(e);
  const hint = m === 'Payment required'
    ? 'The round-robin module is not part of this workspace&rsquo;s plan. A platform admin turns it on per plan in Modules &amp; Plans.'
    : escapeHtml(m);
  return '<div class="card"><div class="card-body"><h3>' + what + ' could not load</h3><p>' + hint + '</p>' +
    (retry ? '<button class="btn btn-secondary btn-sm" onclick="' + retry + '">Retry</button>' : '') +
    '</div></div>';
}
// The strategy is an API enum (`round_robin` / `weighted` / `random`); the badge shows the
// console's own wording for it, never the raw value.
// Only the two strategies the assignment engine implements are offered when creating a team
// (src/round_robin/engine.rs: round_robin | least_loaded; anything else is refused 'Unknown
// strategy'). The two retired values are still LABELLED, so a team created before this change
// shows on its card why its assignments are refused instead of a raw slug.
const RR_STRATEGY_LABELS = { round_robin: 'Round robin', least_loaded: 'Least busy', weighted: 'Weighted (not supported by the assignment engine)', random: 'Random (not supported by the assignment engine)' };
function rrStrategyLabel(s) { return RR_STRATEGY_LABELS[s] || s; }
async function loadRoundRobinTab() {
  const el = document.getElementById('rrContent');
  if (!el) return;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading teams...</div>';
  try {
    RR_TEAMS = famList(await API.get('/round-robin/teams'), 'teams');
    if (!RR_TEAMS.length) {
      el.innerHTML = card('Teams', '<div class="empty-state"><div class="empty-icon">🔄</div><h3>No round-robin teams yet</h3>' +
        '<p>Create a team, add members, then assignments distribute automatically.</p></div>', '');
      return;
    }
    let h = '';
    RR_TEAMS.forEach(function (t) {
      h += card('🔄 ' + fh(t.name) + ' <span class="badge badge-muted">' + fh(rrStrategyLabel(t.strategy)) + '</span>' +
        ' <span class="badge badge-' + (t.is_active ? 'success' : 'muted') + '">' + (t.is_active ? 'active' : 'off') + '</span>',
        '<div id="rrMembers-' + t.id + '"><div class="loading-wrap"><div class="spinner"></div> Loading members...</div></div>' +
        '<div style="margin-top:12px"><button class="btn btn-secondary btn-xs" onclick="rrAddMember(\'' + t.id + '\')">+ Add member</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="rrAssignments(\'' + t.id + '\')">Assignments</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="rrToggleTeam(\'' + t.id + '\',' + (t.is_active ? 'false' : 'true') + ')">' + (t.is_active ? 'Turn off' : 'Turn on') + '</button> ' +
        '<button class="btn btn-ghost btn-xs" onclick="rrDeleteTeam(\'' + t.id + '\')">Delete</button></div>' +
        '<div id="rrAssign-' + t.id + '" style="margin-top:12px"></div>', '');
      rrLoadMembers(t.id);
    });
    el.innerHTML = h;
  } catch (e) { el.innerHTML = rrErr('Round Robin', e, 'loadRoundRobinTab()'); }
}
async function rrLoadMembers(teamId) {
  const el = document.getElementById('rrMembers-' + teamId);
  if (!el) return;
  try {
    const members = famList(await API.get('/round-robin/teams/' + teamId + '/members'), 'members');
    el.innerHTML = dataTable(['Member (user id)', 'Weight', 'Max concurrent', 'Active', 'Actions'],
      members.map(function (m) {
        return [fh(m.user_id), m.weight, m.max_concurrent_bookings,
          m.is_active ? '<span class="badge badge-success">yes</span>' : '<span class="badge badge-muted">no</span>',
          // MEMBERSHIP, NOT DELETION (kanban t_d7474aee): this removes a person from THIS routing pool
          // and their account is untouched, so the button says so. "Remove" beside a person's name read
          // as removing the person.
          '<button class="btn btn-ghost btn-xs" data-ops="rr-remove-from-pool" onclick="rrRemoveMember(\'' + teamId + '\',\'' + m.id + '\')">Remove from pool</button>'];
      }), 'No members on this team yet.');
  } catch (e) { el.innerHTML = rrErr('Team members', e, "rrLoadMembers('" + teamId + "')"); }
}
function rrNewTeam() {
  showModal('New Round-Robin Team',
    '<div class="form-group"><label>Name</label><input type="text" id="rrName"></div>' +
    '<div class="form-group"><label>Description</label><input type="text" id="rrDesc"></div>' +
    '<div class="form-group"><label>Strategy</label><select id="rrStrategy">' +
      '<option value="round_robin">Round robin (take turns)</option><option value="least_loaded">Least busy (fewest open bookings)</option>' +
      '</select></div>' +
    '<div class="form-group"><label>Scope</label><select id="rrScope">' +
      '<option value="global">Whole workspace</option></select></div>' +
    '<p class="form-hint">Round robin takes turns; least busy picks the teammate with the fewest open bookings. A team covers this workspace&rsquo;s bookings.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="rrCreateTeam()">Create</button>');
}
async function rrCreateTeam() {
  const name = ((document.getElementById('rrName') || {}).value || '').trim();
  if (!name) { toast('Team name is required', 'error'); return; }
  try {
    await API.post('/round-robin/teams', {
      name: name,
      description: ((document.getElementById('rrDesc') || {}).value || '').trim() || null,
      strategy: document.getElementById('rrStrategy').value,
      scope_type: document.getElementById('rrScope').value
    });
    closeModal(); toast('Team created', 'success'); loadRoundRobinTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
async function rrToggleTeam(id, active) {
  try {
    await API.patch('/round-robin/teams/' + id, { is_active: active });
    toast(active ? 'Team turned on' : 'Team turned off', 'success'); loadRoundRobinTab();
  } catch (e) { toast('Update failed: ' + e.message, 'error'); }
}
function rrDeleteTeam(id) {
  if (!confirm('Delete this team? Its members and assignment history go with it.')) return;
  API.del('/round-robin/teams/' + id)
    .then(function () { toast('Team deleted', 'success'); loadRoundRobinTab(); })
    .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}
// The picker reads THIS workspace's roster from GET /api/auth/team/members (the same list the
// Inbox assignment picker uses: any signed-in member may read it). This modal used to ask the
// operator to PASTE A RAW USER ID and told them "there is no endpoint that lists an account's
// users from here" — untrue: that route exists and is tenant-scoped, so the id was the only
// thing the screen was missing. If the roster cannot be read, the modal says why instead of
// offering an empty box.
async function rrAddMember(teamId) {
  let roster = [];
  try {
    roster = famList(await API.get('/auth/team/members'), 'members');
  } catch (e) {
    toast('Could not load the workspace members: ' + planGateText(e), 'error');
    return;
  }
  const active = roster.filter(function (u) { return u && u.id && u.is_active !== false; });
  if (!active.length) {
    toast('This account has no other members yet. Invite a teammate first, then add them to a team.', 'error');
    return;
  }
  const opts = active.map(function (u) {
    const label = (u.name && String(u.name).trim()) ? String(u.name).trim() : (u.email || u.id);
    const mail = (u.email && label !== u.email) ? ' — ' + u.email : '';
    return '<option value="' + u.id + '">' + escapeHtml(label + mail) + '</option>';
  }).join('');
  showModal('Add Team Member',
    '<div class="form-group"><label>Workspace member</label><select id="rrUserId">' + opts + '</select></div>' +
    '<p class="form-hint">Everyone listed is a person on this workspace. Only active members are offered.</p>' +
    '<div class="form-group"><label>Weight (stored; the two strategies here do not use it)</label><input type="number" id="rrWeight" value="1" min="1"></div>' +
    '<div class="form-group"><label>Max concurrent bookings (least busy stops offering someone at this many)</label><input type="number" id="rrMax" value="10" min="1"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="rrCreateMember(\'' + teamId + '\')">Add</button>');
}
async function rrCreateMember(teamId) {
  const uid = ((document.getElementById('rrUserId') || {}).value || '').trim();
  if (!uid) { toast('Choose a member to add', 'error'); return; }
  try {
    await API.post('/round-robin/teams/' + teamId + '/members', {
      user_id: uid,
      weight: parseInt(document.getElementById('rrWeight').value, 10) || 1,
      max_concurrent_bookings: parseInt(document.getElementById('rrMax').value, 10) || 10
    });
    closeModal(); toast('Member added', 'success'); rrLoadMembers(teamId);
  } catch (e) { toast('Add failed: ' + e.message, 'error'); }
}
function rrRemoveMember(teamId, memberId) {
  API.del('/round-robin/teams/' + teamId + '/members/' + memberId)
    .then(function () { toast('Member removed', 'success'); rrLoadMembers(teamId); })
    .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
}
async function rrAssignments(teamId) {
  const el = document.getElementById('rrAssign-' + teamId);
  if (!el) return;
  try {
    const a = famList(await API.get('/round-robin/teams/' + teamId + '/assignments'), 'assignments');
    el.innerHTML = dataTable(['Assigned', 'Member', 'Contact', 'Status'],
      a.map(function (x) {
        return [x.assigned_at ? new Date(x.assigned_at).toLocaleString() : '—',
          fh(x.member_id), fh(x.contact_id), fh(x.status)];
      }), 'No assignments yet on this team.');
  } catch (e) { el.innerHTML = rrErr('Assignments', e, "rrAssignments('" + teamId + "')"); }
}
TAB_RENDERERS['round-robin'] = () => {
    return pageHeader('Round Robin', 'Teams, members and assignment history',
      '<button class="btn btn-primary btn-sm" onclick="rrNewTeam()">+ New Team</button>') +
    '<p style="color:var(--text-secondary);margin-bottom:16px">Create a team, add members, then new contacts are distributed automatically across the team. Teams and members are stored per workspace.</p>' +
    '<div id="rrContent"><div class="loading-wrap"><div class="spinner"></div> Loading teams...</div></div>';
  };

TAB_LOADERS['round-robin'] = async () => { await loadRoundRobinTab(); };
