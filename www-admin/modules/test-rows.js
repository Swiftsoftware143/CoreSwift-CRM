/* CoreSwift ADMIN console module: test-rows
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── REMOVE TEST ROWS (kanban t_dcd01365) ─────────────────────────────────────────────────────
// The dry run is the DEFAULT and the only way to obtain a selection: the server hands back the
// exact ids plus a signed listing, and the delete call must echo BOTH plus a typed word. Nothing
// on this screen decides what a test row is — the tier and the evidence it carries are the
// server's answer, rendered verbatim, so the operator is never asked to trust a colour:
//   A  non-routable address  — no mailbox can exist there, so the row is a test row from itself
//   B  machine identity      — probe-/canary-/verify-/zz- naming, or a workspace stamped a harness
//   C  name shape only       — REPORTED, never selectable: "it looks like a probe" is not proof
// A workspace where a person signs in, a portfolio company, a delivery sink and a standing fixture
// are refused by the server and are shown here with the server's own refusal sentence.
let TEST_ROWS = { body: null, chosen: {}, typed: '' };

async function loadTestRows() {
  const wrap = document.getElementById('testRowsWrap');
  if (wrap) wrap.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Scanning for rows that prove themselves test rows…</div>';
  TEST_ROWS = { body: null, chosen: {}, typed: '' };
  try {
    TEST_ROWS.body = await API.post('/v1/admin/test-rows', { dry_run: true });
  } catch (e) {
    TEST_ROWS.body = { failed: planGateText(e) };
  }
  renderTestRows();
}

function testRowsBadge(tier) {
  const map = { A: ['#16a34a', 'tier A · non-routable'], B: ['#d97706', 'tier B · machine identity'], C: ['#64748b', 'tier C · report only'] };
  const m = map[tier] || ['#64748b', tier];
  return `<span style="display:inline-block;padding:2px 8px;border-radius:999px;font-size:.72rem;font-weight:600;color:#fff;background:${m[0]}">${escapeHtml(m[1])}</span>`;
}

function renderTestRows() {
  const wrap = document.getElementById('testRowsWrap');
  if (!wrap) return;
  const b = TEST_ROWS.body;
  if (!b) { wrap.innerHTML = '<div class="empty-state">Nothing to show yet.</div>'; return; }
  if (b.failed) { wrap.innerHTML = '<div class="empty-state">' + escapeHtml(b.failed) + '</div>'; return; }

  const t = b.totals || {};
  let h = `<div class="card"><div class="card-body">
    <p style="margin:0 0 10px"><strong>${(t.tier_a || 0) + (t.tier_b || 0)}</strong> row(s) in <strong>${(b.workspaces || []).length}</strong> workspace(s) prove themselves test rows. Nothing has been deleted — pick the rows, then type the words.</p>
    <p style="margin:0;color:var(--text-muted);font-size:.85rem">Tier A: ${t.tier_a || 0} · Tier B: ${t.tier_b || 0} · Tier C (reported only): ${t.tier_c || 0} · protected machinery: ${t.protected || 0}. The listing is valid until ${escapeHtml(b.listing_expires_at || '')}; after that, scan again.</p>
  </div></div>`;

  (b.workspaces || []).forEach(ws => {
    h += `<div class="card" style="margin-top:14px"><div class="card-body">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap">
        <div><strong>${escapeHtml(ws.workspace)}</strong> <span style="color:var(--text-muted);font-size:.82rem">(${escapeHtml(ws.slug)})</span></div>
        <div style="font-size:.82rem;color:var(--text-muted)">A ${ws.counts.tier_a} · B ${ws.counts.tier_b} · C ${ws.counts.tier_c} · protected ${ws.counts.protected}</div>
      </div>`;
    if (ws.refused) {
      h += `<div style="margin-top:10px;padding:10px 12px;border-left:3px solid #d97706;background:rgba(217,119,6,.08);border-radius:6px;font-size:.86rem">Nothing here can be removed: ${escapeHtml(ws.refusal)}</div>`;
    }
    if (!ws.rows.length) {
      h += `<p style="color:var(--text-muted);font-size:.86rem;margin:10px 0 0">No candidate rows.</p>`;
    } else {
      h += `<div class="table-wrap" style="margin-top:10px"><table><thead><tr>
        <th style="width:34px"></th><th>Address</th><th>Name</th><th>Tier</th><th>Why it counts</th></tr></thead><tbody>`;
      ws.rows.forEach(r => {
        const can = r.deletable && !ws.refused;
        const note = r.protected ? ` · protected (${escapeHtml(r.protected)})` : '';
        h += `<tr>
          <td>${can ? `<input type="checkbox" ${TEST_ROWS.chosen[r.id] ? 'checked' : ''} onchange="testRowsToggle('${r.id}', this.checked)" aria-label="Select ${escapeHtml(r.email || r.name)}">` : ''}</td>
          <td>${r.email ? escapeHtml(r.email) : '<em style="color:var(--text-muted)">no address</em>'}${note}</td>
          <td>${escapeHtml(r.name)}</td>
          <td>${testRowsBadge(r.tier)}</td>
          <td style="font-size:.84rem;color:var(--text-muted)">${escapeHtml(r.why)}</td>
        </tr>`;
      });
      h += '</tbody></table></div>';
      if (ws.truncated) h += `<p style="color:var(--text-muted);font-size:.8rem;margin:8px 0 0">Only the first rows are listed here; the counts above are complete.</p>`;
    }
    h += '</div></div>';
  });

  const pw = b.probe_workspaces || [];
  if (pw.length) {
    const deletable = pw.filter(w => w.deletable);
    h += `<div class="card" style="margin-top:14px;border-left:3px solid #d97706"><div class="card-body">
      <h3 style="margin:0 0 6px">Probe workspaces (${pw.length})</h3>
      <p style="margin:0 0 10px;color:var(--text-muted);font-size:.86rem">A probe SIGNUP leaves a workspace and a user and <strong>no contacts</strong>, so the row scan above cannot see it. These workspaces prove themselves machinery: the harness stamp the registering tool wrote (<code>probe_harness</code>) is proof on its own, and a name/slug shape counts only when every member signs in with a machine address. A workspace where a person signs in, every portfolio workspace, and the standing console-boot fixture the gate signs in as are all refused with the server's own sentence.</p>
      <div class="table-wrap" style="margin-top:4px"><table><thead><tr>
        <th>Workspace</th><th>Members</th><th>Contacts</th><th>Why it counts</th></tr></thead><tbody>`;
    pw.forEach(w => {
      h += `<tr>
        <td><strong>${escapeHtml(w.workspace)}</strong> <span style="color:var(--text-muted);font-size:.8rem">(${escapeHtml(w.slug)})</span></td>
        <td>${w.members}</td><td>${w.contacts}</td>
        <td style="font-size:.84rem;color:var(--text-muted)">${escapeHtml(w.why)}${w.refusal ? ' — <strong>refused:</strong> ' + escapeHtml(w.refusal) : ''}</td>
      </tr>`;
    });
    h += `</tbody></table></div>`;
    h += deletable.length
      ? `<div style="margin-top:12px;display:flex;gap:12px;align-items:center;flex-wrap:wrap">
           <button class="btn btn-primary btn-sm" id="probeWsGo" onclick="deleteProbeWorkspaces()">Delete ${deletable.length === 1 ? 'this probe workspace' : 'these ' + deletable.length + ' probe workspaces'}</button>
           <span id="probeWsState" style="font-size:.84rem;color:var(--text-muted)">Removes the workspace, its members and every row it owns. This cannot be undone.</span>
         </div>`
      : `<p style="margin:12px 0 0;font-size:.84rem;color:var(--text-muted)">No probe workspace here can be removed by this panel — the server's refusal is shown beside each one.</p>`;
    h += `</div></div>`;
  }

  h += `<div class="card" style="margin-top:14px"><div class="card-body" id="testRowsBar">
    <div style="display:flex;gap:12px;align-items:center;flex-wrap:wrap">
      <button class="btn btn-secondary btn-sm" onclick="testRowsSelectAll()">Select every deletable row</button>
      <button class="btn btn-secondary btn-sm" onclick="testRowsClear()">Clear selection</button>
      <span id="testRowsCount" style="font-size:.88rem"></span>
      <input id="testRowsWord" type="text" placeholder="type DELETE TEST ROWS" aria-label="Type the confirmation words"
             style="max-width:240px" value="${escapeHtml(TEST_ROWS.typed)}" oninput="testRowsTyped(this.value)">
      <button id="testRowsGo" class="btn btn-danger btn-sm" onclick="testRowsDelete()">Delete selected</button>
    </div>
    <p id="testRowsHint" style="margin:10px 0 0;font-size:.83rem;color:var(--text-muted)"></p>
  </div></div>`;

  wrap.innerHTML = h;
  updateTestRowsBar();
}

function testRowsCount() { return Object.keys(TEST_ROWS.chosen).length; }

function updateTestRowsBar() {
  const n = testRowsCount();
  const c = document.getElementById('testRowsCount');
  const go = document.getElementById('testRowsGo');
  const hint = document.getElementById('testRowsHint');
  if (c) c.textContent = n + ' selected';
  if (go) {
    go.textContent = n ? ('Delete ' + n + ' row(s)') : 'Delete selected';
    go.disabled = !(n > 0 && TEST_ROWS.typed.trim() === 'DELETE TEST ROWS');
  }
  if (hint) hint.textContent = n
    ? (TEST_ROWS.typed.trim() === 'DELETE TEST ROWS'
        ? 'Ready: ' + n + ' row(s) will be removed from the database, with one audit record per workspace.'
        : 'Type DELETE TEST ROWS to arm the button.')
    : 'Select the rows that should go. Tier C rows and machinery are not selectable.';
}

function testRowsToggle(id, on) {
  if (on) TEST_ROWS.chosen[id] = true; else delete TEST_ROWS.chosen[id];
  updateTestRowsBar();
}

function testRowsSelectAll() {
  (TEST_ROWS.body.workspaces || []).forEach(ws => {
    if (ws.refused) return;
    ws.rows.forEach(r => { if (r.deletable) TEST_ROWS.chosen[r.id] = true; });
  });
  renderTestRows();
}

function testRowsClear() { TEST_ROWS.chosen = {}; renderTestRows(); }

function testRowsTyped(v) { TEST_ROWS.typed = v; updateTestRowsBar(); }

async function testRowsDelete() {
  const ids = Object.keys(TEST_ROWS.chosen);
  const go = document.getElementById('testRowsGo');
  if (!ids.length) return;
  if (go) { go.disabled = true; go.textContent = 'Deleting…'; }
  try {
    const res = await API.post('/v1/admin/test-rows', {
      dry_run: false, ids: ids, confirm: 'DELETE TEST ROWS', listing: TEST_ROWS.body.listing
    });
    toast('Removed ' + res.deleted + ' row(s).', 'success');
    const wrap = document.getElementById('testRowsWrap');
    if (wrap) {
      wrap.innerHTML = '<div class="card"><div class="card-body"><h3 style="margin:0 0 8px">Removed ' +
        res.deleted + ' row(s)</h3>' +
        (res.workspaces || []).map(w => '<div style="font-size:.88rem;margin:4px 0">' + escapeHtml(w.workspace) +
          ' — ' + w.deleted + ' row(s), audit record ' + escapeHtml(w.audit_id) + '</div>').join('') +
        '<button class="btn btn-secondary btn-sm" style="margin-top:12px" onclick="loadTestRows()">Scan again</button></div></div>';
    }
  } catch (e) {
    // The server refuses the WHOLE call when any row no longer proves itself — nothing was
    // deleted. Show its sentence verbatim: it names every offending id and why.
    const wrap = document.getElementById('testRowsWrap');
    if (wrap) {
      wrap.innerHTML = '<div class="card"><div class="card-body"><h3 style="margin:0 0 8px">Nothing was deleted</h3>' +
        '<p style="white-space:pre-wrap;font-size:.86rem">' + escapeHtml(planGateText(e)) + '</p>' +
        '<button class="btn btn-secondary btn-sm" onclick="loadTestRows()">Scan again</button></div></div>';
    }
  }
}
// Delete the PROBE WORKSPACES the scan found, through the panel's own tenant door
// (`POST /api/admin/tenants/bulk-delete`), which re-applies the portfolio/registry guards. The
// contact scan's ids are deliberately NOT reused: a workspace id in a contact-listing token would
// delete the wrong kind of row.
async function deleteProbeWorkspaces() {
  const ids = ((TEST_ROWS.body && TEST_ROWS.body.probe_workspaces) || []).filter(w => w.deletable).map(w => w.tenant_id);
  if (!ids.length) return;
  if (!window.confirm('Delete ' + ids.length + ' probe workspace(s)? This removes the workspace, its members and every row it owns.')) return;
  const btn = document.getElementById('probeWsGo');
  const st = document.getElementById('probeWsState');
  if (btn) { btn.disabled = true; btn.textContent = 'Deleting…'; }
  try {
    const res = await API.post('/admin/tenants/bulk-delete', { ids: ids });
    const failed = (res && res.failed) || [];
    const deleted = res && typeof res.deleted === 'number' ? res.deleted : 0;
    toast('Removed ' + deleted + ' probe workspace(s).' + (failed.length ? ' ' + failed.length + ' refused.' : ''), failed.length ? 'error' : 'success');
    await loadTestRows();
  } catch (e) {
    if (st) { st.style.color = '#dc2626'; st.textContent = 'Could not delete: ' + (e && e.message ? e.message : e); }
    if (btn) { btn.disabled = false; btn.textContent = 'Delete probe workspaces'; }
  }
}

TAB_RENDERERS['test-rows'] = () => {
    return pageHeader('Test Rows',
      'Rows that prove from themselves that they are test rows \u2014 a non-routable address, a machine identity, or a workspace stamped as a probe harness. Scan first: nothing is removed until you pick the rows and type the words.',
      '<button class="btn btn-secondary btn-sm" onclick="loadTestRows()">\uD83D\uDD04 Scan again</button>') +
    '<div id="testRowsWrap"><div class="loading-wrap"><div class="spinner"></div> Scanning for rows that prove themselves test rows...</div></div>';
  };

TAB_LOADERS['test-rows'] = async () => { await loadTestRows(); };
