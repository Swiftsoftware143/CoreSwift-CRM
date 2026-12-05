/* CoreSwift console module: round-robin
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ---------------------------------------------------------------- ROUND ROBIN
let RR_TEAMS = [];
function roundRobinShell() {
  // "Hand a lead to the team" was the missing half: POST /api/round-robin/assign had no caller, so the
  // teams on this screen rotated for nobody. The button only appears once a team exists to rotate.
  return pageHeader('Round Robin', 'Teams, members and assignment history',
    '<button class="btn btn-secondary btn-sm" onclick="rrAssignLead()">Hand a lead to the team</button> ' +
    '<button class="btn btn-primary btn-sm" onclick="rrNewTeam()">+ New Team</button>') +
  '<div id="rrContent"><div class="loading-wrap"><div class="spinner"></div> Loading teams...</div></div>';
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
        '<button class="btn btn-ghost btn-xs" onclick="rrDeleteTeam(\'' + t.id + '\')">Delete team</button></div>' +
        '<div id="rrAssign-' + t.id + '" style="margin-top:12px"></div>', '');
      rrLoadMembers(t.id);
    });
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Round Robin', e); }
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
          '<button class="btn btn-ghost btn-xs" title="takes them out of this queue; their account is untouched" onclick="rrRemoveMember(\'' + teamId + '\',\'' + m.id + '\')">Remove from pool</button>'];
      }), 'No members on this team yet.');
  } catch (e) { famErr(el, 'Team members', e); }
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
    '<p class="form-hint">Round robin takes turns; least busy picks the teammate with the fewest open bookings. A team covers this account&rsquo;s bookings.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="rrCreateTeam()">Create</button>');
}
async function rrCreateTeam() {
  const name = (document.getElementById('rrName').value || '').trim();
  if (!name) { toast('Team name is required', 'error'); return; }
  try {
    await API.post('/round-robin/teams', {
      name: name,
      description: (document.getElementById('rrDesc').value || '').trim() || null,
      strategy: document.getElementById('rrStrategy').value,
      scope_type: document.getElementById('rrScope').value
    });
    closeModal(); toast('Team created', 'success'); loadRoundRobinTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function rrDeleteTeam(id) {
  confirmThen('Delete this team?', function () {
    API.del('/round-robin/teams/' + id)
      .then(function () { toast('Team deleted', 'success'); loadRoundRobinTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
// The picker reads THIS workspace's roster from GET /api/auth/team/members — the same list the
// Inbox assignment picker uses (any signed-in member may read it). This modal used to ask for a
// RAW USER ID and claimed "the platform exposes no endpoint that lists an account’s users";
// that route exists and is tenant-scoped, so the id box was the only thing missing a source.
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
    '<p class="form-hint">Everyone listed is a person on this account. Only active members are offered.</p>' +
    '<div class="form-group"><label>Weight (stored; the two strategies here do not use it)</label><input type="number" id="rrWeight" value="1" min="1"></div>' +
    '<div class="form-group"><label>Max concurrent bookings (least busy stops offering someone at this many)</label><input type="number" id="rrMax" value="10" min="1"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="rrCreateMember(\'' + teamId + '\')">Add</button>');
}
async function rrCreateMember(teamId) {
  const uid = (document.getElementById('rrUserId').value || '').trim();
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
  confirmThen('Remove this person from the round-robin team? They stop receiving its leads.', function () {
    API.del('/round-robin/teams/' + teamId + '/members/' + memberId)
      .then(function () { toast('Member removed', 'success'); rrLoadMembers(teamId); })
      .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
  });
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
  } catch (e) { famErr(el, 'Assignments', e); }
}

async function rrAssignLead() {
  let teams = [];
  try { teams = (await API.get('/round-robin/teams')) || []; } catch (_) {}
  teams = Array.isArray(teams) ? teams : [];
  if (!teams.length) { toast('Create a team first — assignment needs one to rotate around.', 'info'); return; }
  const opts = teams.map(function (t) { return '<option value="' + escapeHtmlAttr(String(t.id)) + '">' + escapeHtml(t.name || t.id) + '</option>'; }).join('');
  showModal('Hand a lead to the team',
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 12px">Round robin gives the next lead to the next person in turn, so the work spreads instead of landing on whoever answers first.</p>' +
    '<div class="form-group"><label>Team</label><select id="rrTeam">' + opts + '</select></div>' +
    '<div class="form-group"><label>Contact email (optional)</label><input type="text" id="rrContact" placeholder="the person being handed over"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button><button class="btn btn-primary" id="rrGo">Assign now</button>');
  document.getElementById('rrGo').onclick = async function () {
    const team_id = document.getElementById('rrTeam').value;
    const email = (document.getElementById('rrContact').value || '').trim();
    let contact_id = null;
    if (email) {
      try {
        const found = await API.get('/contacts/search?q=' + encodeURIComponent(email));
        const list = (found && (found.contacts || found.items)) || [];
        const hit = list.find(function (c) { return (c.email || '').toLowerCase() === email.toLowerCase(); });
        contact_id = hit ? hit.id : null;
        if (!contact_id) { toast('No contact with that email — the lead is assigned without one.', 'info'); }
      } catch (_) {}
    }
    try {
      const r = await API.post('/round-robin/assign', { team_id: team_id, contact_id: contact_id });
      closeModal();
      const who = (r && (r.assigned_to_name || r.assigned_to_email || (r.member && (r.member.name || r.member.email)))) || 'the next person in turn';
      toast('Assigned to ' + who, 'success');
      if (typeof loadRoundRobinTab === 'function') loadRoundRobinTab();
    } catch (e) { toast('Could not assign: ' + (e.message || e), 'error'); }
  };
}
TAB_RENDERERS['round-robin'] = roundRobinShell;
TAB_LOADERS['round-robin'] = loadRoundRobinTab;