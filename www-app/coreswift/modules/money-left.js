/* CoreSwift console module: money-left (kanban t_8b1f5c98)
 * "Money left on the table" — one screen, FOUR groups of people this account is leaving money on:
 * unpaid invoices, open quotes, stalled deals, quiet leads. Each person appears once, in the first
 * group that fits. Money owed and the quiet-lead estimate are never added together, and the
 * estimate is shown only with at least 10 won deals and 30 closed deals in the last 12 months.
 * "Create follow-up" writes ONE draft into the Approvals queue — nothing sends until Approve there.
 */

/* Inline guide content lives in modules/guide.js -> window.appGuidePages['money-left']. */

const MONEY_LEFT_STATE = { data: null };

TAB_RENDERERS['money-left'] = function moneyLeftRenderer() {
  return pageHeader('Money left on the table',
      'Four groups of people you are leaving money on — one row per person, in the first group that fits',
      '<button class="btn btn-secondary btn-sm" onclick="loadMoneyLeft()">Refresh</button>') +
    '<div class="config-desc" id="moneyLeftGuideLine" style="margin:-4px 0 12px">' +
      'Order: unpaid invoices, open quotes, stalled deals, quiet leads. Each person appears once, in ' +
      'the first group that fits. Money owed and the quiet-lead estimate are never added into one ' +
      'total, and the estimate is shown only when the last 12 months hold at least 10 won deals and ' +
      '30 closed deals. Nothing is sent: Create follow-up leaves one draft in Approvals.' +
    '</div>' +
    '<div id="moneyLeftMeta" class="config-desc" style="margin-bottom:12px"></div>' +
    '<div id="moneyLeftBody"><div class="loading-wrap"><div class="spinner"></div> Reading your records...</div></div>';
};

TAB_LOADERS['money-left'] = function () { loadMoneyLeft(); };

async function loadMoneyLeft() {
  const el = document.getElementById('moneyLeftBody');
  if (!el) return;
  let d;
  try { d = await API.get('/v1/money-left/report'); }
  catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error)">' +
      'Could not build the report just now: ' + escapeHtml(e.message || String(e)) + '</p></div></div>';
    return;
  }
  MONEY_LEFT_STATE.data = d;
  renderMoneyLeft(d);
}

function moneyLeftTile(label, value, sub) {
  return '<div style="flex:1;min-width:170px;background:var(--bg-card);border:1px solid var(--border);' +
    'border-radius:10px;padding:10px 14px"><div style="font-size:11px;color:var(--text-muted);' +
    'text-transform:uppercase;letter-spacing:.04em">' + escapeHtml(label) + '</div>' +
    '<div style="font-size:20px;font-weight:700">' + escapeHtml(value) + '</div>' +
    (sub ? '<div class="config-desc" style="margin-top:2px">' + escapeHtml(sub) + '</div>' : '') + '</div>';
}

function moneyLeftGroupTotal(g) {
  if (g.key === 'quiet_leads') return '';   /* the estimate is printed separately, never as owed money */
  if (!g.totals || !g.totals.length) return '';
  if (g.total_cents !== null && g.currency) {
    return g.totals[0].total_label;
  }
  /* more than one currency: never one figure */
  return g.totals.map(function (t) { return t.total_label; }).join(' + ');
}

function renderMoneyLeft(d) {
  const el = document.getElementById('moneyLeftBody');
  if (!el) return;
  const groups = Array.isArray(d.groups) ? d.groups : [];
  const est = d.estimate || {};
  const meta = document.getElementById('moneyLeftMeta');
  if (meta) {
    meta.innerHTML = 'As of ' + escapeHtml(d.as_of || '') + '. ' +
      ((d.notes && d.notes.length) ? d.notes.map(function (n) { return escapeHtml(n); }).join(' ') : '');
  }
  /* Four tiles — each group's OWN number. No combined total anywhere. */
  const tiles = '<div style="display:flex;gap:10px;flex-wrap:wrap;margin-bottom:14px">' +
    groups.map(function (g) {
      const sub = g.key === 'quiet_leads'
        ? (est.eligible ? 'Estimate ' + (est.amount_label || '') : 'No dollar value')
        : moneyLeftGroupTotal(g);
      return moneyLeftTile(g.label + ' (' + g.count + ')', String(g.count), sub || '');
    }).join('') + '</div>';

  const parts = groups.map(function (g) {
    const rows = Array.isArray(g.rows) ? g.rows : [];
    const head = '<div style="display:flex;justify-content:space-between;gap:12px;flex-wrap:wrap;' +
      'align-items:baseline"><div><strong>' + escapeHtml(g.label) + '</strong> — ' +
      escapeHtml(g.rule) + '</div><div class="config-desc">' + escapeHtml(String(g.count)) +
      ' ' + (g.count === 1 ? 'person' : 'people') +
      (g.key !== 'quiet_leads' && g.total_cents !== null && g.currency
        ? ' · ' + escapeHtml(moneyLeftGroupTotal(g)) : '') + '</div></div>';
    if (!g.available) {
      return '<div class="card" style="margin-bottom:14px"><div class="card-body">' + head +
        '<p class="config-desc" style="margin:10px 0 0">' + escapeHtml(g.note || 'Not switched on yet.') +
        '</p></div></div>';
    }
    if (!rows.length) {
      return '<div class="card" style="margin-bottom:14px"><div class="card-body">' + head +
        '<p class="config-desc" style="margin:10px 0 0">' + escapeHtml(g.note || 'Nobody is in this group right now.') +
        '</p></div></div>';
    }
    const tableRows = rows.map(function (r) {
      const who = '<strong>' + escapeHtml(r.name || '—') + '</strong>' +
        (r.email ? '<div class="config-desc">' + escapeHtml(r.email) + '</div>' : '') +
        (r.do_not_contact ? ' <span class="badge">Do not contact</span>' : '');
      const amount = (r.amount_label ? escapeHtml(r.amount_label)
        : (g.key === 'quiet_leads' ? '<span class="config-desc">counted, no dollar value</span>' : '—'));
      const cid = escapeHtmlAttr(r.contact_id || '');
      const gkey = escapeHtmlAttr(g.key || '');
      const btn = r.can_email
        ? '<button type="button" class="btn btn-ghost btn-sm" onclick="moneyLeftFollowUp(\'' + cid + '\',\'' +
          gkey + '\',this)">Create follow-up</button>'
        : '<span class="config-desc">' + (r.do_not_contact ? 'Asked not to be contacted' : 'No email address') +
          ' — call instead</span>';
      return [who, escapeHtml(r.detail || ''), amount, btn];
    });
    const table = dataTable(['Person', 'Why they are on the list',
      g.key === 'quiet_leads' ? 'Value' : 'Amount', 'Follow-up'], tableRows, 'Nobody in this group.');
    return '<div style="margin-bottom:18px">' +
      '<div class="card" style="margin-bottom:6px"><div class="card-body">' + head + '</div></div>' +
      table + '</div>';
  });

  /* The estimate panel: always labelled Estimate, and only a dollar figure when it is earned. */
  const estLine = est.eligible
    ? '<strong>Estimate</strong>: ' + escapeHtml(est.amount_label || '') + ' — ' +
      escapeHtml(est.sentence || '') + '<div class="config-desc" style="margin-top:4px">' +
      'An estimate, not money owed. It is never added to the invoice or quote totals.</div>'
    : '<strong>Estimate</strong>: no dollar value shown. ' + escapeHtml(est.sentence || '') +
      '<div class="config-desc" style="margin-top:4px">' +
      'Won deals (last 12 months): ' + escapeHtml(String(est.won_deals_12m || 0)) +
      ' · closed deals: ' + escapeHtml(String(est.closed_deals_12m || 0)) +
      ' · the estimate needs ' + escapeHtml(String(est.min_won_deals || 10)) + ' won and ' +
      escapeHtml(String(est.min_closed_deals || 30)) + ' closed.</div>';

  el.innerHTML = tiles +
    (parts.join('') || '<div class="card"><div class="card-body"><div class="empty-state">' +
      '<div class="empty-icon">💸</div><h3>Nothing left on the table</h3>' +
      '<p>No one in this account fits any of the four groups right now.</p></div></div></div>') +
    '<div class="card"><div class="card-body">' + estLine + '</div></div>';
}

async function moneyLeftFollowUp(contactId, group, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Drafting...'; }
  let r;
  try { r = await API.post('/v1/money-left/follow-up', { contact_id: contactId, group: group }); }
  catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Create follow-up'; }
    toast(e.message || String(e), 'error');
    return;
  }
  if (btn) { btn.disabled = false; btn.textContent = 'Draft ready'; }
  const d = r.draft || {};
  const to = (function () {
    const g = (MONEY_LEFT_STATE.data && MONEY_LEFT_STATE.data.groups) || [];
    for (let i = 0; i < g.length; i++) {
      const rows = g[i].rows || [];
      for (let j = 0; j < rows.length; j++) if (rows[j].contact_id === contactId) return rows[j].email || '';
    }
    return '';
  })();
  const body = '<div class="config-desc" style="margin-bottom:10px">' + escapeHtml(r.sentence || '') +
      (r.created === false ? ' Nothing new was made.' : '') + '</div>' +
    '<div class="form-group"><label>To</label><input type="text" readonly value="' +
      escapeHtmlAttr(to || (d.audience_to || '')) + '"></div>' +
    '<div class="form-group"><label>Subject</label><input type="text" readonly value="' +
      escapeHtmlAttr(d.subject || '') + '"></div>' +
    '<div class="form-group"><label>Message</label><textarea rows="10" readonly>' +
      escapeHtml(d.body || '') + '</textarea></div>' +
    '<div class="config-desc">Edit or decline it in Approvals. Nothing is sent until you press Approve there.</div>';
  showModal('Follow-up draft', body,
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary btn-sm" onclick="closeModal();switchTab(\'approvals\')">Open Approvals</button>');
}
