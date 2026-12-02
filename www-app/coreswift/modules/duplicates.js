/* CoreSwift console module: duplicates
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ── Duplicates: the pipeline-cleanliness report ── (kanban 2026-11-01)
// GET /api/account-match/duplicates answers
//   { groups:[{kind:'phone'|'name', key, count, contact_ids:[uuid]}], total_groups, contacts_in_groups }
// — contacts of the SIGNED-IN workspace that share a normalised phone number, or a normalised
// first+last name. Email is deliberately not a key: `idx_contacts_tenant_email` is unique per
// tenant, so an email collision is impossible and a report keyed on it could only return {}.
//
// The route is gated by the `account_match` module (granted on every paid plan, off on Free), so a
// Free workspace gets a 402 and this pane must print the SERVER's sentence rather than an empty
// "no duplicates" table — "you have none" and "you are not allowed to look" are different answers.
//
// The pane DETECTS; it does not merge on its own. A group of two or more records carries a Merge
// action: choose the record you KEEP, preview exactly what will move, then press Merge. The endpoint
// is POST /api/account-match/merge — a dry run by default (it runs the real transaction and rolls it
// back) and a mutation only with `confirm: true`. GET /api/account-match/merges returns the log.
// Every row also keeps its Edit button into the existing contact editor, so an operator can fix a
// record instead of merging it.
// The name lookup is paged (100/page, the server's ceiling) and BOUNDED: if a group names a contact
// beyond the page budget the row falls back to the id, and the header says the lookup was partial,
// so a truncated read can never look like "that contact does not exist".
const DUP_MAX_GROUPS = 25;
const DUP_PAGE_BUDGET = 5; // x100 = at most 500 contacts resolved by name

// Panel state: the groups currently painted, and the contacts resolved from Contacts, so the Merge
// dialog can name what it is about to join instead of showing ids.
let DUP_STATE = { groups: [], byId: {} };
let DUP_MERGE = null; // { survivor_id, loser_id } while the picker is open

// Friendly names for the tables the merge report counts. The server names the tables; the screen
// says what a person would call the rows.
const DUP_RECORD_LABELS = [
  ['events', 'timeline events'], ['messages', 'messages'], ['link_clicks', 'link clicks'],
  ['deals', 'deals'], ['bookings', 'booking orders'], ['paid_bookings', 'paid bookings'],
  ['tickets', 'support tickets'], ['score_history', 'score changes'],
  ['outbound_messages', 'outbound messages'], ['mapping_runs', 'mapping runs'],
  ['round_robin', 'round-robin assignments']
];

function duplicatesShell() {
  return pageHeader('Duplicates', 'Contacts in this account that look like the same person',
    '<button class="btn btn-secondary btn-sm" onclick="loadDuplicatesTab()">Refresh</button>') +
  '<div id="duplicatesBody"><div class="loading-wrap"><div class="spinner"></div> Loading duplicates...</div></div>';
}

function dupWho(id) {
  const c = DUP_STATE.byId[String(id)];
  if (!c) return { name: String(id).slice(0, 8) + '…', sub: 'not on the first pages of Contacts' };
  const nm = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.name || '(no name)';
  const bits = [];
  if (c.email) bits.push(c.email);
  if (c.phone) bits.push(c.phone);
  return { name: nm, sub: bits.join(' · ') || 'no email or phone on file' };
}

async function loadDuplicatesTab() {
  const el = document.getElementById('duplicatesBody');
  if (!el) return;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading duplicates...</div>';
  let report;
  try {
    report = await API.get('/account-match/duplicates?limit=' + DUP_MAX_GROUPS);
  } catch (e) {
    // The 402 arm carries the server's own sentence (API.call fills err.planMessage) — print that,
    // never a bare "HTTP 402", and never an empty table a reader would mistake for a clean bill.
    if (e && e.planGate) {
      el.innerHTML = card('Duplicate detection is not on this plan',
        '<p style="color:var(--text-secondary);margin:0 0 10px">' + escapeHtml(e.planMessage || 'This feature is not included in your current plan.') + '</p>' +
        '<button class="btn btn-primary btn-sm" onclick="showUpgradeBanner()">See plans</button>');
      return;
    }
    el.innerHTML = card('Duplicates unavailable',
      '<p style="color:var(--text-secondary);margin:0">' + escapeHtml(e && e.message ? e.message : String(e)) + '</p>');
    return;
  }

  const groups = (report && Array.isArray(report.groups)) ? report.groups : [];
  const totalGroups = (report && typeof report.total_groups === 'number') ? report.total_groups : groups.length;
  const inGroups = (report && typeof report.contacts_in_groups === 'number') ? report.contacts_in_groups : 0;
  DUP_STATE = { groups: groups, byId: {} };

  if (!groups.length) {
    el.innerHTML = card('No duplicates found',
      '<div class="empty-state"><div style="font-size:32px">✅</div>' +
      '<h3>Every contact looks distinct</h3>' +
      '<p style="color:var(--text-secondary)">No two active contacts in this account share a phone number or a first and last name. This screen re-reads the report every time you open it — run it again after an import.</p></div>');
    dupLoadMergeLog(el);
    return;
  }

  // Resolve the ids the report named to real people, so a row reads "Dana Ruiz" and not a uuid.
  const wanted = new Set();
  groups.slice(0, DUP_MAX_GROUPS).forEach(function (g) {
    (g.contact_ids || []).forEach(function (id) { wanted.add(String(id)); });
  });
  const byId = {};
  let resolvedAll = true;
  try {
    for (let pg = 1; pg <= DUP_PAGE_BUDGET; pg++) {
      const rows = famList(await API.get('/contacts?page=' + pg + '&per_page=100'), 'contacts');
      rows.forEach(function (c) { byId[String(c.id)] = c; });
      if (rows.length < 100) break;
      const stillMissing = [...wanted].filter(function (id) { return !byId[id]; });
      if (!stillMissing.length) break;
      if (pg === DUP_PAGE_BUDGET) resolvedAll = false;
    }
  } catch (_) {
    resolvedAll = false; // names are a nicety; the ids and the Edit button still work
  }
  const missingNames = [...wanted].filter(function (id) { return !byId[id]; }).length;
  if (missingNames) resolvedAll = false;
  DUP_STATE.byId = byId;

  function who(id) { return dupWho(id); }

  const phoneGroups = groups.filter(function (g) { return g.kind === 'phone'; });
  const nameGroups = groups.filter(function (g) { return g.kind === 'name'; });

  function groupCard(g, title, why) {
    const ids = (g.contact_ids || []);
    const rows = ids.map(function (id) {
      const w = who(id);
      return [
        escapeHtml(w.name),
        escapeHtml(w.sub),
        '<button class="btn btn-ghost btn-xs" onclick="editContact(\'' + String(id) + '\')">Edit</button>'
      ];
    });
    const gi = DUP_STATE.groups.indexOf(g);
    const mergeBtn = ids.length >= 2
      ? '<button class="btn btn-primary btn-xs" style="margin-right:6px" onclick="dupOpenMerge(' + gi + ')">Merge two of these…</button>'
      : '';
    return card(title + ' — ' + escapeHtml(g.key) + ' <span class="badge">' + ids.length + ' records</span>',
      '<p style="color:var(--text-secondary);font-size:12px;margin:0 0 8px">' + escapeHtml(why) + '</p>' +
      '<div style="margin:0 0 8px">' + mergeBtn +
      '<span style="color:var(--text-secondary);font-size:12px">Merging folds the record you do not keep into the one you do — tags, lists, field values and history move with it.</span></div>' +
      dataTable(['Contact', 'Email · Phone', ''], rows, 'No contacts in this group.'));
  }

  let h = card('What this report is',
    '<p style="margin:0;color:var(--text-secondary);font-size:13px">' +
    escapeHtml(String(inGroups)) + ' active contacts sit in ' + escapeHtml(String(totalGroups)) +
    ' group' + (totalGroups === 1 ? '' : 's') + ' that look like the same person — ' +
    'by shared phone number, or by the same first and last name. Nothing is merged automatically: ' +
    'use <strong>Merge two of these</strong> when you know two rows are one person, or open a record ' +
    'and edit it if you would rather keep both.' +
    (resolvedAll ? '' : ' <strong>Some names could not be resolved</strong> (the lookup stops after ' +
      (DUP_PAGE_BUDGET * 100) + ' contacts) — those rows show the record id instead, and their Edit button still opens the right contact.') +
    '</p>');
  h += '<br>';

  if (phoneGroups.length) {
    h += '<h3 style="margin:0 0 8px">Same phone number (' + phoneGroups.length + ')</h3>';
    phoneGroups.forEach(function (g) {
      h += groupCard(g, '📞 Share', 'These records have the same phone number once punctuation and spacing are ignored.');
      h += '<div style="height:10px"></div>';
    });
    h += '<br>';
  }
  if (nameGroups.length) {
    h += '<h3 style="margin:0 0 8px">Same name (' + nameGroups.length + ')</h3>';
    nameGroups.forEach(function (g) {
      h += groupCard(g, '👤 Share', 'These records have the same first and last name. Two real people can share a name — this is a prompt to look, not a verdict.');
      h += '<div style="height:10px"></div>';
    });
  }
  if (totalGroups > groups.length) {
    h += '<p style="color:var(--text-secondary);font-size:12px">Showing the first ' + groups.length +
         ' of ' + escapeHtml(String(totalGroups)) + ' groups.</p>';
  }
  el.innerHTML = h;
  dupLoadMergeLog(el);
}

// ── Merging two records of one group ───────────────────────────────────────────────────────────
// The picker asks which record is KEPT, then previews the merge (dry run) before anything changes.
// The confirm POST is the only call that mutates, and it sends `confirm: true` explicitly.
function dupOpenMerge(gi) {
  const g = DUP_STATE.groups[gi];
  if (!g) return;
  const ids = (g.contact_ids || []).map(String);
  if (ids.length < 2) return;
  DUP_MERGE = { preview: null };
  const picks = ids.map(function (id, i) {
    const w = dupWho(id);
    return '<label style="display:flex;gap:9px;align-items:flex-start;margin:0 0 8px;cursor:pointer">' +
      '<input type="radio" name="dupKeep" value="' + escapeHtmlAttr(id) + '"' + (i === 0 ? ' checked' : '') +
      ' style="margin-top:3px" onchange="dupSyncLoser()">' +
      '<span><strong>' + escapeHtml(w.name) + '</strong><br>' +
      '<span style="color:var(--text-secondary);font-size:12px">' + escapeHtml(w.sub) + '</span></span></label>';
  }).join('');
  showModal('Merge two records',
    '<p style="margin-top:0;color:var(--text-secondary);font-size:13px">Pick the record you <strong>keep</strong>. ' +
    'The other one is folded into it and retired: its tags, list memberships, custom field values, notes, ' +
    'timeline and every deal, booking order and paid booking that pointed at it move to the record you keep. ' +
    'Nothing is deleted, and the merge is recorded.</p>' +
    '<h4 style="margin:12px 0 8px;font-size:14px">Which record do you keep?</h4>' + picks +
    '<div class="form-group" style="margin-top:10px"><label for="dupLoser">Fold this record into it</label>' +
    '<select id="dupLoser" onchange="dupResetPreview()" style="width:100%;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)"></select></div>' +
    '<div id="dupPreview" style="margin-top:12px"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-secondary" onclick="dupPreviewMerge()">Preview what moves</button>' +
    '<button class="btn btn-primary" id="dupMergeConfirm" disabled onclick="dupConfirmMerge()">Merge records</button>', true);
  dupSyncLoser();
}

function dupSyncLoser() {
  const keep = document.querySelector('input[name="dupKeep"]:checked');
  const sel = document.getElementById('dupLoser');
  if (!keep || !sel) return;
  const keepId = String(keep.value);
  DUP_MERGE = { preview: null, survivor_id: keepId, loser_id: null };
  const g = DUP_STATE.groups.find(function (grp) {
    return (grp.contact_ids || []).map(String).indexOf(keepId) !== -1;
  });
  const others = ((g && g.contact_ids) || []).map(String).filter(function (id) { return id !== keepId; });
  sel.innerHTML = others.map(function (id) {
    return '<option value="' + escapeHtmlAttr(id) + '">' + escapeHtml(dupWho(id).name) + '</option>';
  }).join('');
  if (sel.value) DUP_MERGE.loser_id = String(sel.value);
  dupResetPreview();
}

function dupResetPreview() {
  const sel = document.getElementById('dupLoser');
  if (DUP_MERGE && sel) DUP_MERGE.loser_id = sel.value ? String(sel.value) : null;
  if (DUP_MERGE) DUP_MERGE.preview = null;
  const box = document.getElementById('dupPreview');
  if (box) box.innerHTML = '';
  const btn = document.getElementById('dupMergeConfirm');
  if (btn) btn.disabled = true;
}

function dupMergeError(e) {
  return escapeHtml(e && e.message ? e.message : String(e));
}

async function dupPreviewMerge() {
  const box = document.getElementById('dupPreview');
  if (!box || !DUP_MERGE || !DUP_MERGE.survivor_id || !DUP_MERGE.loser_id) return;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Checking what will move...</div>';
  let rep;
  try {
    rep = await API.post('/account-match/merge', {
      survivor_id: DUP_MERGE.survivor_id, loser_id: DUP_MERGE.loser_id, dry_run: true
    });
  } catch (e) {
    box.innerHTML = '<p style="color:var(--danger,#b91c1c);margin:0">' + dupMergeError(e) + '</p>';
    return;
  }
  DUP_MERGE.preview = rep;
  box.innerHTML = dupMergeReportHtml(rep, false);
  const btn = document.getElementById('dupMergeConfirm');
  if (btn) btn.disabled = false;
}

async function dupConfirmMerge() {
  if (!DUP_MERGE || !DUP_MERGE.preview) return;
  const btn = document.getElementById('dupMergeConfirm');
  if (btn) { btn.disabled = true; btn.textContent = 'Merging...'; }
  let rep;
  try {
    rep = await API.post('/account-match/merge', {
      survivor_id: DUP_MERGE.survivor_id, loser_id: DUP_MERGE.loser_id, dry_run: false, confirm: true
    });
  } catch (e) {
    const box = document.getElementById('dupPreview');
    if (box) box.innerHTML = '<p style="color:var(--danger,#b91c1c);margin:0">' + dupMergeError(e) + '</p>';
    if (btn) { btn.disabled = false; btn.textContent = 'Merge records'; }
    return;
  }
  const box = document.getElementById('dupPreview');
  if (box) box.innerHTML = dupMergeReportHtml(rep, true);
  if (btn) { btn.textContent = 'Merged'; btn.disabled = true; }
  // Re-read the report behind the dialog so the merged group is gone from the list.
  DUP_MERGE = null;
  setTimeout(function () { closeModal(); loadDuplicatesTab(); }, 1800);
}

function dupMergeReportHtml(rep, done) {
  const m = rep.moves || {};
  const idm = m.identity || {};
  const rec = m.records || {};
  const kept = rep.survivor || {};
  const gone = rep.loser || {};
  const keptName = ((kept.first_name || '') + ' ' + (kept.last_name || '')).trim() || 'the record you keep';
  const goneName = ((gone.first_name || '') + ' ' + (gone.last_name || '')).trim() || 'the other record';
  const items = [];
  if ((m.tags_moved || []).length) items.push('<strong>Tags that move:</strong> ' + escapeHtml(m.tags_moved.join(', ')));
  if ((m.tags_already_present || []).length) items.push('<strong>Tags ' + escapeHtml(keptName) + ' already had:</strong> ' + escapeHtml(m.tags_already_present.join(', ')));
  (m.tags_kept_conflict || []).forEach(function (t) {
    items.push('<strong>Tag not applied:</strong> ' + escapeHtml(t.name) + ' — ' + escapeHtml(keptName) +
      ' already carries a ' + escapeHtml(t.category || 'status') + ' tag, and only one of those can hold.');
  });
  if ((m.lists_moved || []).length) items.push('<strong>Lists that move:</strong> ' + escapeHtml(m.lists_moved.join(', ')));
  if ((m.lists_already_member || []).length) items.push('<strong>Lists ' + escapeHtml(keptName) + ' was already in:</strong> ' + escapeHtml(m.lists_already_member.join(', ')));
  (m.fields_moved || []).forEach(function (f) {
    items.push('<strong>Field moves:</strong> ' + escapeHtml(f.field) + ' = ' + escapeHtml(f.value));
  });
  (m.fields_kept_conflict || []).forEach(function (f) {
    items.push('<strong>Field kept on ' + escapeHtml(keptName) + ':</strong> ' + escapeHtml(f.field) + ' — kept ' +
      escapeHtml(f.kept) + ', the other record had ' + escapeHtml(f.discarded));
  });
  if (m.notes_appended) items.push('<strong>Notes:</strong> the other record\'s notes are appended to ' + escapeHtml(keptName) + '\'s, marked as merged.');
  if (idm.email === 'moves_to_survivor') items.push('<strong>Email address:</strong> moves to ' + escapeHtml(keptName) + ' (it had none).');
  if (idm.email === 'survivor_keeps') items.push('<strong>Email address:</strong> ' + escapeHtml(keptName) + ' keeps its own; the other address is kept on the retired record only.');
  if ((idm.filled_from_loser || []).length) items.push('<strong>Filled in from the other record:</strong> ' + escapeHtml(idm.filled_from_loser.join(', ')));
  if ((m.metadata_keys || []).length) items.push('<strong>Extra profile fields carried over:</strong> ' + escapeHtml(m.metadata_keys.join(', ')));
  const counted = DUP_RECORD_LABELS.filter(function (p) { return Number(rec[p[0]] || 0) > 0; })
    .map(function (p) { return Number(rec[p[0]]) + ' ' + p[1]; });
  if (counted.length) items.push('<strong>Records repointed, never deleted:</strong> ' + escapeHtml(counted.join(', ')));
  if (m.loser_score_row_kept) items.push('<strong>Score:</strong> ' + escapeHtml(keptName) + ' keeps its own score; the retired record keeps its scoring row for the audit trail.');
  const total = Number(m.records_total || 0);
  const conflicts = (m.tags_kept_conflict || []).length + (m.fields_kept_conflict || []).length;
  const head = done
    ? '<p style="margin:0 0 8px;color:var(--success,#15803d);font-weight:600">Merged. ' + escapeHtml(goneName) +
      ' is retired and ' + escapeHtml(keptName) + ' now holds its history.</p>'
    : '<p style="margin:0 0 8px;font-weight:600">' + escapeHtml(goneName) + ' → ' + escapeHtml(keptName) +
      ' · ' + String(total) + ' row' + (total === 1 ? '' : 's') + ' to repoint' +
      (conflicts ? ', ' + String(conflicts) + ' value' + (conflicts === 1 ? '' : 's') + ' kept on the survivor' : '') + '</p>';
  const foot = done
    ? '<p style="margin:10px 0 0;color:var(--text-secondary);font-size:12px">Recorded in the merge log' +
      (rep.merge_log_id ? ' (' + escapeHtml(String(rep.merge_log_id).slice(0, 8)) + '…)' : '') +
      '. The merged record keeps its own row, deactivated — nothing was deleted.</p>'
    : '<p style="margin:10px 0 0;color:var(--text-secondary);font-size:12px">This is a preview: nothing has changed yet. ' +
      'Press <strong>Merge records</strong> to do it.</p>';
  return '<div style="border:1px solid var(--border);border-radius:10px;padding:12px;background:var(--bg-secondary)">' +
    head +
    (items.length ? '<ul style="margin:0;padding-left:18px;font-size:13px;line-height:1.65">' +
      items.map(function (i) { return '<li>' + i + '</li>'; }).join('') + '</ul>' : '') +
    foot + '</div>';
}

// The merge log: every merge this workspace has made, newest first.
async function dupLoadMergeLog(el) {
  let data = null;
  try { data = await API.get('/account-match/merges?limit=20'); } catch (_) { return; }
  const rows = (data && Array.isArray(data.merges)) ? data.merges : [];
  if (!rows.length) return;
  const body = rows.map(function (r) {
    const moved = r.moved || {};
    const total = Number(moved.records_total || 0);
    return '<tr><td>' + escapeHtml(new Date(r.merged_at).toLocaleString()) + '</td>' +
      '<td>' + escapeHtml(r.survivor_name || '—') + '</td>' +
      '<td>' + escapeHtml(r.loser_name || '—') + '</td>' +
      '<td style="text-align:right">' + (total ? String(total) : '—') + '</td></tr>';
  }).join('');
  const wrap = document.createElement('div');
  wrap.innerHTML = '<br>' + card('Recently merged',
    '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 8px">Each merge is recorded with the records and values it moved. ' +
    'A merged-away record is deactivated, not deleted: it keeps its own row, and its history now belongs to the record that was kept.</p>' +
    '<div class="table-wrap"><table><thead><tr><th>When</th><th>Kept</th><th>Folded in</th><th style="text-align:right" title="History, click and money rows repointed to the record that was kept">Records repointed</th></tr></thead>' +
    '<tbody>' + body + '</tbody></table></div>');
  el.appendChild(wrap);
}

TAB_RENDERERS['duplicates'] = duplicatesShell;
TAB_LOADERS['duplicates'] = loadDuplicatesTab;