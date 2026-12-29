/* CoreSwift console module: pipelines
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// Ask CoreSwift to move this account onto a plan (fleet convention: ADASwift, FunnelSwift,
// MissedCall, WorkflowSwift and IncentiveSwift all give a customer a one-press way to ASK while
// self-serve checkout is closed. CoreSwift had only the sentence "plan changes are made by
// CoreSwift", i.e. a plan screen with no action at all — a dead end for the customer who wants up).
//
// WHY the PUBLIC contact intake and not the tenant ticket route: checkout and the plan writers are
// retired here (tenant tokens get 403 from POST/PATCH /api/billing/subscription) and the tenant
// ticket route is plan-gated AND tenant-scoped — measured live 2026-10-22 on a fresh Free workspace:
//   POST /api/tickets -> 402 {"message":"Support tickets is not available on your current plan..."}
// and every ticket read is `WHERE tenant_id = <caller's own>` (src/tickets/handlers.rs), so a request
// filed in the customer's own store would be a black hole: the operator's Support Tickets screen only
// ever lists the OPERATOR's own workspace. CoreSwift's tickets are a tenant's support desk for ITS
// customers, not a platform inbox.
// WHICH INTAKE (measured 2026-11-11): /api/public/support-request, the same route the app's own
// contact page uses. It writes the ticket with NO workspace (the queue labels it "Website visitor"
// and the platform admin's list carries it — `tenant_id IS NULL` is one of the arms the operator's
// read includes), and it QUEUES THE OPERATOR ALERT: "A support request needs an answer: ...".
// The older /api/public/contact intake wrote the row and told nobody — measured live on a probe
// identity: 201 with the ticket stored and the owner-alert row count unchanged, while the same
// probe through /api/public/support-request queued exactly one alert. On an install with no payment
// provider this request is the only way a customer can buy, so a silent ticket is a lost sale.
// Nothing is charged and no plan changes here: the team reads the alert and makes the switch.
const PLAN_REQUEST_INTAKE = '/api/public/support-request';

// ---------------------------------------------------------------- PIPELINES / DEALS
// The DEAL TAB (David, 2026-11-20 — kanban t_2df68850).
//
// The deal record is CoreSwift's `opportunities` table; this tab is the software-wide surface over
// it. Nothing here is industry-specific: an account that needs courier fields (Xride) adds them
// as CUSTOM FIELDS, which is the same mechanism any other industry uses.
//
// Money is shown per currency, never added across currencies. David's standing rule (2026-11-20):
// the US DOLLAR is the default currency, so an account that has not chosen one prices its deals in
// USD and reports in USD — nobody is asked to choose one first, and a first deal is never refused.
let PL_DATA = [];
let PL_FILTER = { q: '', owner_id: '', stage_id: '', source: '', status: '', from: '', to: '', rotting: false };
let PL_REPORT = [];          // the workspace DEFAULT currency (what a new deal is priced in)
let PL_REPORTING = null;         // what reports are computed in
let PL_CURRENCY_SOURCE = null;   // 'workspace' (chosen here) or 'standing_default' (USD by rule)
let PL_ISO = [];                 // the real ISO 4217 codes the server accepts
let PL_TEAM = [];
let PL_DETAIL = null;

// Every deal carries a stored rate and the currency that rate converts INTO (David, 2026-11-20).
// A deal already in the reporting currency is worth its own value; anything else is worth
// value × its STORED rate — never today's market, so a past period does not move.
function plReportingValue(deal) {
  const v = Number(deal && deal.value);
  if (!isFinite(v)) return null;
  const cur = ((deal && deal.currency) || '').toUpperCase();
  if (PL_REPORTING && cur === PL_REPORTING) return v;
  if (PL_REPORTING && deal && deal.exchange_rate && (deal.reporting_currency || cur).toUpperCase() === PL_REPORTING) {
    return v * Number(deal.exchange_rate);
  }
  return null;
}

// The currency picker is a real ISO 4217 list from the server, never free text: a three-letter
// string that is not a currency cannot be converted, so it is refused at the source.
function plCurrencyOptions(selected) {
  const codes = (PL_ISO && PL_ISO.length) ? PL_ISO.slice() : [(PL_CURRENCY || 'USD')];
  const sel = (selected || '').toUpperCase();
  let html = '';
  if (sel && codes.indexOf(sel) === -1) html += '<option value="' + sel + '" selected>' + escapeHtml(sel) + '</option>';
  codes.forEach(function (c) {
    html += '<option value="' + c + '"' + (c === sel ? ' selected' : '') + '>' + c + '</option>';
  });
  return html;
}

// Sum a set of deals into the reporting currency, and count the ones that cannot be converted so
// the number is never quietly short.
function plReportingSum(deals, weighted) {
  let total = 0, unconverted = 0;
  (deals || []).forEach(function (d) {
    const v = plReportingValue(d);
    if (v === null) { unconverted += 1; return; }
    total += weighted ? v * (Number(d.probability) || 0) / 100 : v;
  });
  return { total: total, unconverted: unconverted };
}

function plCache(pid) { return PL_DATA.find(function (x) { return x.pipeline.id === pid; }) || null; }

function plCurrencies(deals) {
  const seen = [];
  (deals || []).forEach(function (d) {
    const c = (d.currency || '').trim().toUpperCase();
    if (c && seen.indexOf(c) === -1) seen.push(c);
  });
  return seen;
}

function pipelinesShell() {
  // ONE screen, reached from two entries: Sales > Pipelines & Deals (pipeline setup) and the
  // top-level Deals tab David asked for on 2026-11-20 ("a whole separate tab that says deals").
  // The header used to say "Pipelines & Deals" on BOTH, so opening Deals showed a screen titled
  // something else (t_f621aa30). Title follows the door; the content is one workspace either way.
  const asDeals = STATE.activeTab === 'deals';
  return pageHeader(asDeals ? 'Deals' : 'Pipelines & Deals',
    asDeals
      ? 'Every deal this workspace is working — its stage, its owner, its money'
      : 'Every deal your account is working — by stage, by owner, by currency',
    '<button class="btn btn-primary btn-sm" onclick="plNewPipeline()">+ New Pipeline</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="plCsvImportPick()">⬆ Import deals</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="csvExportDeals()">⬇ Export deals</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="plShowReport()">Reporting</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="plDealSettings()">Deals settings</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="plDealWriterHelp()">Deal writer API</button>') +
  '<div id="dlFieldsWrap" style="margin-bottom:16px"></div>' +
  '<div id="dlLostWrap" style="margin-bottom:16px"></div>' +
  '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end">' +
      '<div style="flex:2 1 220px"><label style="font-size:12px;color:var(--text-secondary)">Search</label>' +
        '<input type="text" id="plFilterQ" placeholder="Deal, note, source or external reference" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<div style="flex:1 1 140px"><label for="plFilterOwner" style="font-size:12px;color:var(--text-secondary)">Owner</label>' +
        '<select id="plFilterOwner" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"><option value="">Anyone</option></select></div>' +
      '<div style="flex:1 1 140px"><label for="plFilterStage" style="font-size:12px;color:var(--text-secondary)">Stage</label>' +
        '<select id="plFilterStage" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"><option value="">Any stage</option></select></div>' +
      '<div style="flex:1 1 130px"><label style="font-size:12px;color:var(--text-secondary)">Source</label>' +
        '<input type="text" id="plFilterSource" placeholder="Any" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<div style="flex:1 1 120px"><label for="plFilterStatus" style="font-size:12px;color:var(--text-secondary)">Status</label>' +
        '<select id="plFilterStatus" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          '<option value="">All</option><option value="open">Open</option><option value="won">Won</option><option value="lost">Lost</option></select></div>' +
      '<div style="flex:1 1 130px"><label for="plFilterFrom" style="font-size:12px;color:var(--text-secondary)">Created from</label>' +
        '<input type="date" id="plFilterFrom" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<div style="flex:1 1 130px"><label for="plFilterTo" style="font-size:12px;color:var(--text-secondary)">Created to</label>' +
        '<input type="date" id="plFilterTo" style="width:100%;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<div style="flex:0 0 auto"><label style="font-size:12px;color:var(--text-secondary)">&nbsp;</label>' +
        '<button class="btn btn-primary btn-sm" onclick="plApplyFilters()">Filter</button> ' +
        '<button class="btn btn-ghost btn-sm" onclick="plClearFilters()">Clear</button></div>' +
    '</div>' +
    '<div style="margin-top:10px;font-size:12px;color:var(--text-secondary)">' +
      '<label style="cursor:pointer"><input type="checkbox" id="plFilterRotting" onchange="plApplyFilters()"> Only deals with no activity in 14 days</label>' +
      ' <span id="plCurrencyNote" style="margin-left:12px"></span>' +
    '</div>' +
  '</div></div>' +
  '<div id="plReport"></div>' +
  '<div id="plContent"><div class="loading-wrap"><div class="spinner"></div> Loading deals...</div></div>';
}

function plFilterQuery() {
  const parts = [];
  if (PL_FILTER.q) parts.push('q=' + encodeURIComponent(PL_FILTER.q));
  if (PL_FILTER.owner_id) parts.push('owner_id=' + encodeURIComponent(PL_FILTER.owner_id));
  if (PL_FILTER.stage_id) parts.push('stage_id=' + encodeURIComponent(PL_FILTER.stage_id));
  if (PL_FILTER.source) parts.push('source=' + encodeURIComponent(PL_FILTER.source));
  if (PL_FILTER.status) parts.push('status=' + encodeURIComponent(PL_FILTER.status));
  if (PL_FILTER.from) parts.push('from=' + PL_FILTER.from);
  if (PL_FILTER.to) parts.push('to=' + PL_FILTER.to);
  if (PL_FILTER.rotting) parts.push('rotting=true');
  return parts.length ? '?' + parts.join('&') : '';
}

function plApplyFilters() {
  PL_FILTER.q = (document.getElementById('plFilterQ') || {}).value || '';
  PL_FILTER.owner_id = (document.getElementById('plFilterOwner') || {}).value || '';
  PL_FILTER.stage_id = (document.getElementById('plFilterStage') || {}).value || '';
  PL_FILTER.source = ((document.getElementById('plFilterSource') || {}).value || '').trim();
  PL_FILTER.status = (document.getElementById('plFilterStatus') || {}).value || '';
  PL_FILTER.from = (document.getElementById('plFilterFrom') || {}).value || '';
  PL_FILTER.to = (document.getElementById('plFilterTo') || {}).value || '';
  PL_FILTER.rotting = !!((document.getElementById('plFilterRotting') || {}).checked);
  loadPipelinesTab();
}

function plClearFilters() {
  PL_FILTER = { q: '', owner_id: '', stage_id: '', source: '', status: '', from: '', to: '', rotting: false };
  ['plFilterQ', 'plFilterSource', 'plFilterFrom', 'plFilterTo'].forEach(function (id) {
    const el = document.getElementById(id); if (el) el.value = '';
  });
  ['plFilterOwner', 'plFilterStage', 'plFilterStatus'].forEach(function (id) {
    const el = document.getElementById(id); if (el) el.value = '';
  });
  const r = document.getElementById('plFilterRotting'); if (r) r.checked = false;
  loadPipelinesTab();
}

async function loadPipelinesTab() {
  const el = document.getElementById('plContent');
  if (!el) return;
  try {
    // Team (owner pickers) and the workspace currency are read once per tab visit; both are needed
    // before a single deal can be created or filtered by owner.
    if (!PL_TEAM.length) {
      try { PL_TEAM = (await API.get('/deals/team')).people || []; } catch (_) {}
      try { await plLoadSources(); } catch (_) {}
    }
    if (PL_CURRENCY === null) {
      try {
        const cur = await API.get('/deals/currency');
        PL_CURRENCY = cur.currency || '';
        PL_REPORTING = cur.reporting_currency || PL_CURRENCY;
        PL_CURRENCY_SOURCE = cur.source || null;
        PL_ISO = cur.iso_currencies || [];
      } catch (_) {}
    }
    const noteEl = document.getElementById('plCurrencyNote');
    if (noteEl) {
      noteEl.innerHTML = PL_CURRENCY
        ? 'Default currency: <strong>' + escapeHtml(PL_CURRENCY) + '</strong>' +
          (PL_CURRENCY_SOURCE === 'standing_default' ? ' <span class="config-desc">(the standing default — set another per workspace)</span>' : '') +
          ' · reports in <strong>' + escapeHtml(PL_REPORTING || PL_CURRENCY) + '</strong> · <a href="#" onclick="plDealSettings();return false">change</a> · <a href="#" onclick="plRefreshRates();return false">refresh rates</a>'
        : '';
    }
    const pipes = famList(await API.get('/pipelines'), 'pipelines');
    PL_DATA = [];
    let stageOptions = '<option value="">Any stage</option>';
    for (const row of pipes) {
      const p = row.pipeline || row;
      let stages = row.stages || [];
      try { stages = famList(await API.get('/pipelines/' + p.id + '/stages'), 'stages'); } catch (_) {}
      PL_DATA.push({ pipeline: p, stages: stages, opps: [] });
      stages.forEach(function (s) {
        stageOptions += '<option value="' + s.id + '"' + (PL_FILTER.stage_id === s.id ? ' selected' : '') + '>' +
          escapeHtml(p.name + ' · ' + s.name) + '</option>';
      });
    }
    const sel = document.getElementById('plFilterStage');
    if (sel) sel.innerHTML = stageOptions;
    const ownerSel = document.getElementById('plFilterOwner');
    if (ownerSel) {
      ownerSel.innerHTML = '<option value="">Anyone</option>' + PL_TEAM.map(function (u) {
        return '<option value="' + u.id + '"' + (PL_FILTER.owner_id === u.id ? ' selected' : '') + '>' + escapeHtml(u.name) + '</option>';
      }).join('');
    }

    let filtered = { deals: [], total: 0, total_value: 0, weighted_value: 0 };
    try { filtered = await API.get('/deals' + plFilterQuery() + (plFilterQuery() ? '&' : '?') + 'per_page=100'); } catch (e) { toast('Deals: ' + e.message, 'error'); }
    const deals = filtered.deals || [];
    // Hand each pipeline the deals that belong to it, so the board and the table read ONE result set.
    PL_DATA.forEach(function (entry) {
      entry.opps = deals.filter(function (d) { return d.pipeline_id === entry.pipeline.id; });
    });

    if (!pipes.length) {
      el.innerHTML = card('Pipelines', '<div class="empty-state"><div class="empty-icon">📈</div>' +
        '<h3>No pipelines yet</h3><p>Create your first sales pipeline to start tracking deals.</p></div>');
      return;
    }

    let h = '';
    for (const entry of PL_DATA) {
      const p = entry.pipeline, stages = entry.stages, opps = entry.opps;
      const won = opps.filter(function (o) { return o.is_won; }).length;
      const lost = opps.filter(function (o) { return o.is_lost; }).length;
      const open = opps.length - won - lost;
      h += '<div class="card" style="margin-bottom:16px">' +
        '<div class="card-header">📈 ' + fh(p.name) +
          ' <span class="badge badge-primary">' + opps.length + ' deals</span> ' +
          '<span class="badge badge-success">' + won + ' won</span> ' +
          '<span class="badge badge-muted">' + open + ' open</span> ' +
          '<span class="badge badge-error">' + lost + ' lost</span>' +
          '<button class="btn btn-secondary btn-xs" onclick="plAddStage(\'' + p.id + '\')">+ Stage</button> ' +
          // kanban t_6adfc57b (Card 4 QUOTES): add a Quoted stage to an existing pipeline (idempotent).
          '<button class="btn btn-secondary btn-xs" onclick="plAddQuotedStage(\'' + p.id + '\')">Add Quoted stage</button> ' +
          '<button class="btn btn-primary btn-xs" onclick="plAddDeal(\'' + p.id + '\')">+ Deal</button> ' +
          '<button class="btn btn-secondary btn-xs" onclick="plStageHooks(\'' + p.id + '\')">Stage hooks</button> ' +
          '<button class="btn btn-ghost btn-xs" onclick="plDeletePipeline(\'' + p.id + '\')">Delete pipeline</button>' +
        '</div><div class="card-body">';
      h += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:12px">';
      if (!stages.length) h += '<span class="config-desc">No stages on this pipeline — add one to move deals through it.</span>';
      stages.forEach(function (s) {
        const stageDeals = opps.filter(function (o) { return o.stage_id === s.id; });
        const cur = plCurrencies(stageDeals);
        // Totals are per currency: a stage holding USD and EUR deals shows two figures, never one sum.
        const totals = cur.map(function (c) {
          const sum = stageDeals.filter(function (o) { return (o.currency || '').toUpperCase() === c; })
            .reduce(function (a, o) { return a + (Number(o.value) || 0); }, 0);
          return plMoney(sum, c);
        }).join(' + ');
        // Beside the per-currency figures, the reporting-currency equivalent from each deal's
        // STORED rate — one number that reconciles, and never a raw mixed sum.
        const repSum = plReportingSum(stageDeals, false);
        const repLine = (PL_REPORTING && cur.length ? ' ≈ ' + plMoney(repSum.total, PL_REPORTING) : '');
        h += '<span class="badge badge-warning" style="padding:6px 10px">' + fh(s.name) +
          (s.probability !== null && s.probability !== undefined ? ' · ' + s.probability + '%' : '') +
          (stageDeals.length ? ' · ' + stageDeals.length + ' (' + totals + repLine + ')' : '') +
          (s.is_won ? ' 🏆' : '') + (s.is_lost ? ' ✕' : '') +
          ' <a href="#" title="Edit stage" onclick="plEditStage(\'' + p.id + '\',\'' + s.id + '\');return false">✎</a>' +
          ' <a href="#" title="Delete stage" onclick="plDeleteStage(\'' + p.id + '\',\'' + s.id + '\');return false">🗑</a>' +
        '</span>';
      });

      h += '<div style="color:var(--text-muted);font-size:12px;margin-bottom:6px">Drag a deal card between stages to move it. Click a card to open the deal.</div>';
      h += plBoard(p, stages, opps);
      h += '</div>';
      const rows = opps.map(function (o) {
        const st = stages.find(function (s) { return s.id === o.stage_id; });
        const owner = PL_TEAM.find(function (u) { return u.id === o.owner_id; });
        return [
          '<a href="#" onclick="plOpenDeal(\'' + o.id + '\');return false">' + fh(o.name) + '</a>',
          plMoney(o.value, o.currency),
          st ? fh(st.name) : '—',
          owner ? fh(owner.name) : (o.external_ref ? '<span class="badge badge-muted">API</span>' : '—'),
          o.probability !== null && o.probability !== undefined ? o.probability + '%' : '—',
          o.is_won ? '<span class="badge badge-success">won</span>'
                   : (o.is_lost ? '<span class="badge badge-error">lost</span>'
                                : '<span class="badge badge-muted">open</span>'),
          o.external_ref ? fh(o.external_ref) : '—',
          '<select onchange="plMoveDeal(\'' + p.id + '\',\'' + o.id + '\',this.value)" ' +
            'style="padding:4px 8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
            '<option value="">Move to…</option>' +
            stages.map(function (s) { return '<option value="' + s.id + '">' + escapeHtml(s.name) + '</option>'; }).join('') +
          '</select>',
          '<button class="btn btn-ghost btn-xs" onclick="plOpenDeal(\'' + o.id + '\')">Open</button> ' +
          '<button class="btn btn-ghost btn-xs" onclick="plDeleteDeal(\'' + p.id + '\',\'' + o.id + '\')">Delete</button>'
        ];
      });
      h += dataTable(['Deal', 'Value', 'Stage', 'Owner', 'Prob.', 'Status', 'Ext. ref', 'Move', ''], rows,
        'No deals match these filters yet.');
      h += '</div>';
    }
    el.innerHTML = h;

    // The filter's own totals, above the board: what the CURRENT filter is worth, per currency.
    const summaryEl = document.getElementById('plReport');
    if (summaryEl) {
      const cur = plCurrencies(deals);
      const totalsLine = cur.length
        ? cur.map(function (c) {
            const rowsC = deals.filter(function (d) { return (d.currency || '').toUpperCase() === c; });
            const total = rowsC.reduce(function (a, d) { return a + (Number(d.value) || 0); }, 0);
            const weighted = rowsC.reduce(function (a, d) {
              return a + ((Number(d.value) || 0) * (Number(d.probability) || 0) / 100);
            }, 0);
            return '<div><strong>' + c + '</strong>: ' + plMoney(total, c) + ' total · ' +
              plMoney(weighted, c) + ' weighted</div>';
          }).join('')
        : '<div style="color:var(--text-secondary)">No deals match these filters.</div>';
      const repSum = plReportingSum(deals, false);
      const repWeighted = plReportingSum(deals, true);
      const repLine = PL_REPORTING
        ? '<div style="margin-top:6px"><strong>In ' + escapeHtml(PL_REPORTING) + '</strong>: ' +
          plMoney(repSum.total, PL_REPORTING) + ' total · ' + plMoney(repWeighted.total, PL_REPORTING) +
          ' weighted' + (repSum.unconverted ? ' · ' + repSum.unconverted + ' deal(s) could not be converted' : '') + '</div>'
        : '';
      summaryEl.innerHTML = '<div class="card" style="margin-bottom:16px"><div class="card-header">📊 What this filter is worth</div>' +
        '<div class="card-body" style="font-size:13px">' + totalsLine + repLine +
        '<div style="color:var(--text-secondary);font-size:12px;margin-top:6px">' + deals.length + ' deal(s) shown. Weighted value = value × probability. Amounts are never added across currencies; the reporting line uses the rate each deal stored.</div>' +
        '</div></div>';
    }
  } catch (e) { famErr(el, 'Pipelines', e); }
}

// ── reporting card (win rate, days to close, rotting) ──────────────────────────────────────
async function plLoadReport() {
  try {
    const r = await API.get('/deals/report');
    PL_REPORT = r.reports || [];
  } catch (_) { PL_REPORT = []; }
}

async function plShowReport() {
  await plLoadReport();
  let body = '';
  if (!PL_REPORT.length) body = '<p class="config-desc">No pipeline yet — create one to see reporting.</p>';
  PL_REPORT.forEach(function (rep) {
    body += '<h4 style="margin:12px 0 6px">' + escapeHtml(rep.pipeline_name) + ' · ' + escapeHtml(rep.currency || 'no currency') + '</h4>' +
      '<div style="display:flex;gap:14px;flex-wrap:wrap;font-size:13px">' +
        '<div><div class="config-desc">Open</div><strong>' + rep.open_count + ' · ' + plMoney(rep.open_value, rep.currency) + '</strong></div>' +
        '<div><div class="config-desc">Weighted</div><strong>' + plMoney(rep.open_weighted_value, rep.currency) + '</strong></div>' +
        '<div><div class="config-desc">Won</div><strong>' + rep.won_count + ' · ' + plMoney(rep.won_value, rep.currency) + '</strong></div>' +
        '<div><div class="config-desc">Lost</div><strong>' + rep.lost_count + ' · ' + plMoney(rep.lost_value, rep.currency) + '</strong></div>' +
        '<div><div class="config-desc">Win rate</div><strong>' + Math.round((rep.win_rate || 0) * 100) + '%</strong></div>' +
        '<div><div class="config-desc">Avg days to close</div><strong>' + (rep.avg_days_to_close || 0) + '</strong></div>' +
        '<div><div class="config-desc">Rotting (' + rep.rot_days + 'd)</div><strong>' + rep.rotting_count + '</strong></div>' +
      '</div>';
    // The same pipeline in the workspace's REPORTING currency, computed from each deal's stored
    // rate. This is the one figure a mixed-currency workspace reads (David's condition 6).
    const rm = rep.reporting;
    if (rm && rm.currency) {
      body += '<div style="margin-top:8px;padding:8px;border:1px solid var(--border);border-radius:6px">' +
        '<div class="config-desc">In the reporting currency (' + escapeHtml(rm.currency) + ')</div>' +
        '<div style="display:flex;gap:14px;flex-wrap:wrap;font-size:13px">' +
          '<div><div class="config-desc">Open</div><strong>' + plMoney(rm.open_value, rm.currency) + '</strong></div>' +
          '<div><div class="config-desc">Weighted</div><strong>' + plMoney(rm.open_weighted_value, rm.currency) + '</strong></div>' +
          '<div><div class="config-desc">Won</div><strong>' + plMoney(rm.won_value, rm.currency) + '</strong></div>' +
          '<div><div class="config-desc">Lost</div><strong>' + plMoney(rm.lost_value, rm.currency) + '</strong></div>' +
          '<div><div class="config-desc">Win rate</div><strong>' + Math.round((rm.win_rate || 0) * 100) + '%</strong></div>' +
          (rm.unconverted_count ? '<div><div class="config-desc">Could not convert</div><strong>' + rm.unconverted_count + '</strong></div>' : '') +
        '</div></div>';
    }
  });
  showModal('Deal reporting', body, '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
}

// ── one deal: detail, timeline, follow-ups, files, custom fields ───────────────────────────
let PL_JOB = null;

async function plOpenDeal(id) {
  try {
    PL_DETAIL = await API.get('/deals/' + id);
    try { PL_JOB = await API.get('/job-done/state/deal/' + encodeURIComponent(id)); } catch (_) { PL_JOB = null; }
    plRenderDeal();
  } catch (e) { toast('Could not open deal: ' + e.message, 'error'); }
}

// MARK JOB DONE (kanban t_7b2f3629): the same one mark the bookings screen has. It starts the
// workspace's JobDone automation (the ready-made one asks for a review after 1 day, reminds once
// after 4 days, then asks for a referral after 7 days). Pressing it twice starts nothing twice.
async function plMarkJobDone() {
  if (!PL_DETAIL) return;
  const id = PL_DETAIL.deal.id;
  try {
    const r = await API.post('/job-done', { kind: 'deal', id: id });
    toast(r.already_done
      ? 'This job was already marked done — nothing was started again.'
      : (r.automations_started > 0
          ? 'Job marked done — the review and referral requests have started.'
          : 'Job marked done.'),
      'success');
    await plOpenDeal(id);
  } catch (e) { toast('Could not mark the job done: ' + ((e && e.message) || e), 'error'); }
}

function plRenderDeal() {
  const d = PL_DETAIL;
  if (!d) return;
  const deal = d.deal;
  const stageName = d.stage ? d.stage.name : '—';
  const statusBadge = deal.is_won ? '<span class="badge badge-success">won</span>'
    : (deal.is_lost ? '<span class="badge badge-error">lost</span>' : '<span class="badge badge-muted">open</span>');

  let fields = '';
  (d.custom_fields || []).forEach(function (f) {
    if (f.field_type === 'money') {
      // A money field is an AMOUNT PLUS ITS OWN CURRENCY CODE (David's condition 7) — the same
      // rules as the deal's value, so it carries a code and a stored rate of its own.
      const amt = (f.money_amount === null || f.money_amount === undefined) ? '' : Number(f.money_amount);
      const cur = f.money_currency || deal.currency || PL_CURRENCY || '';
      fields += '<div class="form-group"><label>' + escapeHtml(f.label) + ' <span class="config-desc">(money)</span></label>' +
        '<div style="display:flex;gap:6px">' +
          '<input type="number" step="0.01" data-money-amount="' + escapeHtml(f.key) + '" value="' + amt + '" placeholder="Amount" style="flex:2">' +
          '<select data-money-currency="' + escapeHtml(f.key) + '" style="flex:1">' + plCurrencyOptions(cur) + '</select>' +
        '</div>' +
        '<div class="config-desc">' + (f.money_exchange_rate
          ? ('stored rate ' + Number(f.money_exchange_rate).toFixed(6) + ' → ' + escapeHtml(f.money_reporting_currency || ''))
          : 'no amount recorded') + '</div></div>';
      return;
    }
    fields += '<div class="form-group"><label>' + escapeHtml(f.label) + '</label>' +
      '<input type="text" data-field="' + escapeHtml(f.key) + '" value="' + escapeHtml(f.value || '') + '"></div>';
  });
  if (!fields) fields = '<div class="config-desc">No custom fields yet — add the ones this industry needs below.</div>';

  const tasks = (d.tasks || []).map(function (t) {
    return '<div style="display:flex;gap:8px;align-items:center;padding:4px 0;border-bottom:1px solid var(--border)">' +
      '<input type="checkbox" ' + (t.completed_at ? 'checked' : '') + ' onchange="plToggleTask(\'' + t.id + '\',this.checked)">' +
      '<span style="flex:1;' + (t.completed_at ? 'text-decoration:line-through;opacity:.6' : '') + '">' + escapeHtml(t.title) + '</span>' +
      '<span class="config-desc">' + (t.due_date ? escapeHtml(t.due_date) : '') + '</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="plDeleteTask(\'' + t.id + '\')">✕</button></div>';
  }).join('') || '<div class="config-desc">No follow-ups yet.</div>';

  const files = (d.attachments || []).map(function (a) {
    return '<div style="display:flex;gap:8px;align-items:center;padding:4px 0;border-bottom:1px solid var(--border)">' +
      '<a href="#" onclick="plDownloadFile(\'' + a.id + '\',\'' + escapeHtml(a.filename) + '\');return false">' + escapeHtml(a.filename) + '</a>' +
      '<span class="config-desc">' + Math.round((a.size_bytes || 0) / 1024) + ' KB</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="plDeleteFile(\'' + a.id + '\')">✕</button></div>';
  }).join('') || '<div class="config-desc">No files yet.</div>';

  const timeline = (d.activities || []).map(function (a) {
    return '<div style="padding:6px 0;border-bottom:1px solid var(--border)">' +
      '<div style="font-size:13px">' + escapeHtml(a.body || a.kind) + '</div>' +
      '<div class="config-desc">' + escapeHtml(a.kind) + ' · ' + escapeHtml((a.actor_label || 'system')) + ' · ' +
      new Date(a.created_at).toLocaleString() + '</div></div>';
  }).join('') || '<div class="config-desc">Nothing has happened yet.</div>';

  const owner = d.owner ? d.owner.name : 'Unassigned';
  const contact = d.contact ? d.contact.name : '—';
  const collaborators = (d.collaborators || []).map(function (c) { return escapeHtml(c.name); }).join(', ') || '—';

  const body =
    '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:10px;font-size:13px">' +
      '<div><div class="config-desc">Stage</div><strong>' + escapeHtml(stageName) + '</strong></div>' +
      '<div><div class="config-desc">Status</div><strong>' + statusBadge + '</strong></div>' +
      '<div><div class="config-desc">Value</div><strong>' + plMoney(deal.value, deal.currency) + '</strong></div>' +
      '<div><div class="config-desc">Weighted</div><strong>' + plMoney(d.weighted_value, deal.currency) + '</strong></div>' +
      // The stored rate is a FACT of this deal: it is what reports read, and it does not move when
      // the market does (David's condition 2).
      '<div><div class="config-desc">Stored rate</div><strong>' +
        (deal.exchange_rate ? ('1 ' + escapeHtml(deal.currency || '') + ' = ' + Number(deal.exchange_rate).toFixed(6) + ' ' +
          escapeHtml(deal.reporting_currency || PL_REPORTING || '')) : '—') + '</strong>' +
        '<div class="config-desc">' + (deal.rate_date ? 'as of ' + new Date(deal.rate_date).toLocaleDateString() : '') + '</div></div>' +
      '<div><div class="config-desc">In ' + escapeHtml(PL_REPORTING || 'reporting') + '</div><strong>' +
        (function () { const rv = plReportingValue(deal); return rv === null ? '—' : plMoney(rv, PL_REPORTING); })() +
        '</strong></div>' +
      '<div><div class="config-desc">Probability</div><strong>' + (deal.probability || 0) + '%</strong></div>' +
      '<div><div class="config-desc">Owner</div><strong>' + escapeHtml(owner) + '</strong></div>' +
      '<div><div class="config-desc">Contact</div><strong>' + escapeHtml(contact) + '</strong></div>' +
      '<div><div class="config-desc">Company</div><strong>' + escapeHtml(d.company_name || '—') + '</strong></div>' +
      '<div><div class="config-desc">Expected close</div><strong>' + escapeHtml(deal.expected_close_date || '—') + '</strong></div>' +
      '<div><div class="config-desc">Days in stage</div><strong>' + (d.days_in_stage || 0) + '</strong></div>' +
      '<div><div class="config-desc">Source</div><strong>' + escapeHtml(deal.source || '—') + '</strong></div>' +
      '<div><div class="config-desc">External ref</div><strong>' + escapeHtml(deal.external_ref || '—') + '</strong></div>' +
      '<div><div class="config-desc">Collaborators</div><strong>' + collaborators + '</strong></div>' +
    '</div>' +
    '<div class="form-group"><label>Notes</label><textarea id="plDetailNotes" rows="3">' + escapeHtml(deal.notes || '') + '</textarea></div>' +
    '<div class="form-group"><label>Owner</label><select id="plDetailOwner"><option value="">Unassigned</option>' +
      PL_TEAM.map(function (u) {
        return '<option value="' + u.id + '"' + (deal.owner_id === u.id ? ' selected' : '') + '>' + escapeHtml(u.name) + '</option>';
      }).join('') + '</select></div>' +
    '<h4 style="margin:14px 0 6px">Custom fields</h4>' + fields +
    '<h4 style="margin:14px 0 6px">Follow-ups</h4>' + tasks +
    '<div style="display:flex;gap:6px;margin-top:8px">' +
      '<input type="text" id="plNewTaskTitle" placeholder="Follow-up…" style="flex:2;padding:6px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
      '<input type="date" id="plNewTaskDue" style="flex:1;padding:6px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
      '<button class="btn btn-secondary btn-sm" onclick="plAddTask()">Add</button></div>' +
    '<h4 style="margin:14px 0 6px">Files</h4>' + files +
    '<div style="margin-top:8px"><input type="file" id="plNewFile" onchange="plUploadFile()"></div>' +
    '<h4 style="margin:14px 0 6px">Timeline</h4>' +
    '<div style="max-height:200px;overflow:auto">' + timeline + '</div>' +
    '<div style="display:flex;gap:6px;margin-top:8px">' +
      '<input type="text" id="plNewNote" placeholder="Add a note…" style="flex:1;padding:6px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
      '<button class="btn btn-secondary btn-sm" onclick="plAddNote()">Add note</button></div>';

  const jobDone = !!(PL_JOB && PL_JOB.job_done);
  const footer =
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-secondary"' + (jobDone ? ' disabled' : '') + ' onclick="plMarkJobDone()">' +
      (jobDone ? 'Job done \u2713' : 'Mark job done') + '</button>' +
    '<button class="btn btn-secondary" onclick="plMarkStatus(\'lost\')">Mark lost</button>' +
    '<button class="btn btn-secondary" onclick="plMarkStatus(\'won\')">Mark won</button>' +
    '<button class="btn btn-primary" onclick="plSaveDeal()">Save</button>';

  showModal(escapeHtml(deal.name), body, footer, true);
}

async function plSaveDeal() {
  if (!PL_DETAIL) return;
  const deal = PL_DETAIL.deal;
  const body = {
    notes: (document.getElementById('plDetailNotes') || {}).value || null,
    owner_id: (document.getElementById('plDetailOwner') || {}).value || null
  };
  const fields = {};
  document.querySelectorAll('[data-field]').forEach(function (el) {
    fields[el.getAttribute('data-field')] = el.value;
  });
  // A money field posts amount + currency, so the server stores the rate that was true that day.
  document.querySelectorAll('[data-money-amount]').forEach(function (el) {
    const key = el.getAttribute('data-money-amount');
    const raw = (el.value || '').trim();
    if (raw === '') { fields[key] = null; return; }
    const sel = document.querySelector('[data-money-currency="' + key + '"]');
    fields[key] = { amount: Number(raw), currency: (sel && sel.value) || PL_CURRENCY || null };
  });
  if (Object.keys(fields).length) body.custom_fields = fields;
  try {
    await API.patch('/deals/' + deal.id, body);
    toast('Deal saved', 'success');
    await plOpenDeal(deal.id);
    loadPipelinesTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

async function plMarkStatus(status) {
  if (!PL_DETAIL) return;
  const deal = PL_DETAIL.deal;
  let lostReason = null;
  if (status === 'lost') {
    let reasons = [];
    try { reasons = (await API.get('/deals/lost-reasons')).reasons || []; } catch (_) {}
    const opts = reasons.filter(function (r) { return r.is_active; })
      .map(function (r) { return '<option value="' + escapeHtml(r.label) + '">' + escapeHtml(r.label) + '</option>'; }).join('');
    showModal('Why was this deal lost?',
      '<div class="form-group"><label>Reason</label><select id="plLostReason"><option value="">No reason</option>' + opts + '</select></div>' +
      '<div class="form-group"><label>Or write your own</label><input type="text" id="plLostReasonFree"></div>',
      '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
      '<button class="btn btn-primary" onclick="plConfirmLost()">Mark lost</button>');
    return;
  }
  try {
    await API.post('/deals/' + deal.id + '/status', { status: status });
    toast('Deal marked ' + status, 'success');
    await plOpenDeal(deal.id);
    loadPipelinesTab();
  } catch (e) { toast('Update failed: ' + e.message, 'error'); }
}

async function plConfirmLost() {
  if (!PL_DETAIL) return;
  const free = ((document.getElementById('plLostReasonFree') || {}).value || '').trim();
  const picked = (document.getElementById('plLostReason') || {}).value || '';
  try {
    await API.post('/deals/' + PL_DETAIL.deal.id + '/status', { status: 'lost', lost_reason: free || picked || null });
    closeModal(); toast('Deal marked lost', 'success');
    await plOpenDeal(PL_DETAIL.deal.id);
    loadPipelinesTab();
  } catch (e) { toast('Update failed: ' + e.message, 'error'); }
}

async function plAddNote() {
  if (!PL_DETAIL) return;
  const body = ((document.getElementById('plNewNote') || {}).value || '').trim();
  if (!body) { toast('Write something first', 'error'); return; }
  try {
    await API.post('/deals/' + PL_DETAIL.deal.id + '/activities', { body: body });
    await plOpenDeal(PL_DETAIL.deal.id);
  } catch (e) { toast('Note failed: ' + e.message, 'error'); }
}

async function plAddTask() {
  if (!PL_DETAIL) return;
  const title = ((document.getElementById('plNewTaskTitle') || {}).value || '').trim();
  if (!title) { toast('Follow-up needs a title', 'error'); return; }
  try {
    await API.post('/deals/' + PL_DETAIL.deal.id + '/tasks', {
      title: title,
      due_date: (document.getElementById('plNewTaskDue') || {}).value || null
    });
    await plOpenDeal(PL_DETAIL.deal.id);
  } catch (e) { toast('Follow-up failed: ' + e.message, 'error'); }
}

async function plToggleTask(taskId, done) {
  if (!PL_DETAIL) return;
  try {
    await API.patch('/deals/' + PL_DETAIL.deal.id + '/tasks/' + taskId, { completed: !!done });
    await plOpenDeal(PL_DETAIL.deal.id);
  } catch (e) { toast('Update failed: ' + e.message, 'error'); }
}

function plDeleteTask(taskId) {
  if (!PL_DETAIL) return;
  confirmThen('Delete this task from the deal?', async function () {
    try {
      await API.del('/deals/' + PL_DETAIL.deal.id + '/tasks/' + taskId);
      await plOpenDeal(PL_DETAIL.deal.id);
    } catch (e) { toast('Delete failed: ' + e.message, 'error'); }
  });
}

function plUploadFile() {
  if (!PL_DETAIL) return;
  const input = document.getElementById('plNewFile');
  const file = input && input.files && input.files[0];
  if (!file) return;
  if (file.size > 6 * 1024 * 1024) { toast('Files must be 6 MB or smaller', 'error'); input.value = ''; return; }
  const reader = new FileReader();
  reader.onload = async function () {
    try {
      const b64 = String(reader.result).split(',')[1] || '';
      await API.post('/deals/' + PL_DETAIL.deal.id + '/attachments', {
        filename: file.name,
        content_type: file.type || 'application/octet-stream',
        content_base64: b64
      });
      toast('File attached', 'success');
      await plOpenDeal(PL_DETAIL.deal.id);
    } catch (e) { toast('Upload failed: ' + e.message, 'error'); }
  };
  reader.readAsDataURL(file);
}

function plDownloadFile(attId, filename) {
  if (!PL_DETAIL) return;
  // A download needs the session token, which a bare link cannot carry — fetch it and hand the
  // browser a blob instead.
  fetch('/api/deals/' + PL_DETAIL.deal.id + '/attachments/' + attId, {
    headers: { 'Authorization': 'Bearer ' + STATE.token }
  }).then(function (r) {
    if (!r.ok) throw new Error('HTTP ' + r.status);
    return r.blob();
  }).then(function (blob) {
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url; a.download = filename || 'attachment';
    document.body.appendChild(a); a.click(); document.body.removeChild(a);
    setTimeout(function () { URL.revokeObjectURL(url); }, 2000);
  }).catch(function (e) { toast('Download failed: ' + e.message, 'error'); });
}

function plDeleteFile(attId) {
  if (!PL_DETAIL) return;
  confirmThen('Delete this attachment from the deal?', async function () {
    try {
      await API.del('/deals/' + PL_DETAIL.deal.id + '/attachments/' + attId);
      await plOpenDeal(PL_DETAIL.deal.id);
    } catch (e) { toast('Delete failed: ' + e.message, 'error'); }
  });
}

// ── the deal writer's contract, shown in the app ──────────────────────────────────────────
function plDealWriterHelp() {
  const origin = window.location.origin;
  const curl = 'curl -X POST ' + origin + '/api/external/deals \\\n' +
    "  -H 'Authorization: Bearer <your API key>' \\\n" +
    "  -H 'Content-Type: application/json' \\\n" +
    '  -d \'{"external_ref":"QUOTE-1042","title":"Airport transfer","value":240,' +
    '"currency":"USD","stage":"Qualified","custom_fields":{"pickup_city":"Miami"}}\'';
  showModal('Deal writer API',
    '<p class="config-desc" style="margin-top:0">An outside system creates and updates deals here. ' +
      'The <strong>external reference</strong> is the identity of the deal: send the same reference twice and the ' +
      'second call updates the same deal instead of creating another one.</p>' +
    '<div class="form-group"><label>1. Create an API key</label><div class="config-desc">Integration Center → API keys. ' +
      'The key resolves the account; a tenant id in the body is ignored.</div></div>' +
    '<div class="form-group"><label>2. Push the deal</label><pre style="white-space:pre-wrap;background:var(--bg-secondary);padding:10px;border-radius:6px;font-size:12px">' +
      escapeHtml(curl) + '</pre></div>' +
    '<div class="form-group"><label>3. Keep it in step</label><div class="config-desc">' +
      'PATCH /api/external/deals/&lt;external_ref&gt;/stage — move a deal.<br>' +
      'POST /api/external/deals/&lt;external_ref&gt;/status — mark it open, won or lost.<br>' +
      'The response says <code>created: true</code> or <code>false</code>, so a re-send is visible, not silent.</div></div>' +
    '<div class="form-group"><label>Workspace currency</label><div class="config-desc">' +
      'A deal takes its currency from the account unless the push states one. Current: <strong id="plCurLabel">' +
      (PL_CURRENCY || 'not set') + '</strong></div>' +
      '<div style="display:flex;gap:6px;margin-top:6px">' +
        '<input type="text" id="plCurrencyInput" maxlength="3" placeholder="USD" style="width:90px;padding:6px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
        '<button class="btn btn-secondary btn-sm" onclick="plSaveCurrency()">Set workspace currency</button></div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>', true);
}

// ── deals settings: the workspace's two currencies, and the rate table they read ───────────
// David's amendment (2026-11-20): an account states a DEFAULT currency (what a new deal is priced
// in) and a REPORTING currency (what its reports are computed in). Both are picked from the real
// ISO 4217 list, and the panel shows the rates the deals will store today.
async function plDealSettings() {
  if (PL_CURRENCY === null || !PL_ISO.length) {
    try {
      const c = await API.get('/deals/currency');
      PL_CURRENCY = c.currency || '';
      PL_REPORTING = c.reporting_currency || PL_CURRENCY;
      PL_CURRENCY_SOURCE = c.source || null;
      PL_ISO = c.iso_currencies || [];
    } catch (_) {}
  }
  let rates = [];
  try { rates = (await API.get('/deals/fx-rates')).rates || []; } catch (_) {}
  const wanted = [PL_CURRENCY, PL_REPORTING, 'USD', 'EUR', 'GBP', 'CAD', 'MXN'];
  const shown = rates.filter(function (r) { return wanted.indexOf(r.currency) !== -1; });
  const rateLine = shown.length
    ? shown.map(function (r) { return r.currency + ' ' + Number(r.usd_rate).toFixed(4) + ' per USD (' + r.as_of + ')'; }).join(' · ')
    : 'No rates in the table yet — press “Refresh rates”.';
  showModal('Deals settings',
    '<div class="form-group"><label>Default currency — what a new deal is priced in</label>' +
      '<select id="dlDefaultCur">' + plCurrencyOptions(PL_CURRENCY) + '</select>' +
      '<div class="config-desc">A deal that names no currency takes this one. <strong>USD is the standing default</strong> — an account that has not chosen here is a dollar workspace, and a first deal is never refused for the want of a default.</div></div>' +
    '<div class="form-group"><label>Reporting currency — what totals and reports compute in</label>' +
      '<select id="dlReportingCur">' + plCurrencyOptions(PL_REPORTING || PL_CURRENCY) + '</select>' +
      '<div class="config-desc">Every deal stores the rate that converts it into this currency, on the day it was written. Changing this re-quotes open history from the rate that was true on each deal\'s own date — it never re-prices from today\'s market.</div></div>' +
    '<div class="form-group"><label>Today\'s rates</label>' +
      '<div class="config-desc" id="dlRateLine">' + escapeHtml(rateLine) + '</div>' +
      '<button class="btn btn-secondary btn-sm" style="margin-top:6px" onclick="plRefreshRates(true)">Refresh rates now</button></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="plSaveCurrency()">Save</button>');
}

async function plRefreshRates(fromSettings) {
  try {
    const r = await API.post('/deals/fx-rates/refresh', {});
    toast('Rates refreshed: ' + (r.stored || 0) + ' currencies for ' + (r.as_of || 'today'), 'success');
    if (fromSettings) plDealSettings();
  } catch (e) { toast('Could not refresh rates: ' + e.message, 'error'); }
}

async function plSaveCurrency() {
  const defEl = document.getElementById('dlDefaultCur');
  const repEl = document.getElementById('dlReportingCur');
  const fallback = ((document.getElementById('plCurrencyInput') || {}).value || '').trim().toUpperCase();
  const body = {};
  if (defEl) body.currency = defEl.value;
  else if (fallback) body.currency = fallback;
  if (repEl) body.reporting_currency = repEl.value;
  if (!body.currency && !body.reporting_currency) { toast('Choose a currency', 'error'); return; }
  try {
    const r = await API.put('/deals/currency', body);
    PL_CURRENCY = r.currency || PL_CURRENCY;
    PL_REPORTING = r.reporting_currency || PL_REPORTING;
    PL_CURRENCY_SOURCE = 'workspace';
    toast('Currencies saved' + (r.deals_requoted ? ' (' + r.deals_requoted + ' deal(s) re-quoted)' : ''), 'success');
    closeModal();
    loadPipelinesTab();
  } catch (e) { toast('Could not set currency: ' + e.message, 'error'); }
}

// ── pipelines, stages, deals (create / move / delete) ─────────────────────────────────────
function plNewPipeline() {
  showModal('New Pipeline',
    '<div class="form-group"><label>Name</label><input type="text" id="plName"></div>' +
    '<div class="form-group"><label>Description</label><input type="text" id="plDesc"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="plCreatePipeline()">Create</button>');
}
async function plCreatePipeline() {
  const name = (document.getElementById('plName').value || '').trim();
  if (!name) { toast('Pipeline name is required', 'error'); return; }
  try {
    await API.post('/pipelines', { name: name, description: (document.getElementById('plDesc').value || '').trim() || null });
    closeModal(); toast('Pipeline created', 'success'); loadPipelinesTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function plDeletePipeline(id) {
  confirmThen('Delete this pipeline (and its stages)?', function () {
    API.del('/pipelines/' + id)
      .then(function () { toast('Pipeline deleted', 'success'); loadPipelinesTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

async function plAddQuotedStage(pid) {
  try {
    const d = await API.post('/pipelines/' + encodeURIComponent(pid) + '/quoted-stage', {});
    toast(d && d.created ? 'Quoted stage added' : 'This pipeline already has a Quoted stage', 'success');
    loadPipelinesTab();
  } catch (e) { toast('Add Quoted stage failed: ' + e.message, 'error'); }
}

function plAddStage(pid) {
  showModal('Add Stage',
    '<div class="form-group"><label>Name</label><input type="text" id="stName" placeholder="Qualified"></div>' +
    '<div class="form-group"><label>Position</label><input type="number" id="stPos" value="0"></div>' +
    '<div class="form-group"><label>Probability %</label><input type="number" id="stProb" min="0" max="100" value="50"></div>' +
    '<div class="form-group"><label>Colour</label><input type="text" id="stColor" value="#6366f1"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="plCreateStage(\'' + pid + '\')">Add</button>');
}
async function plCreateStage(pid) {
  const name = (document.getElementById('stName').value || '').trim();
  if (!name) { toast('Stage name is required', 'error'); return; }
  try {
    await API.post('/pipelines/' + pid + '/stages', {
      name: name,
      position: parseInt(document.getElementById('stPos').value, 10) || 0,
      probability: parseInt(document.getElementById('stProb').value, 10),
      color: (document.getElementById('stColor').value || '').trim() || null
    });
    closeModal(); toast('Stage added', 'success'); loadPipelinesTab();
  } catch (e) { toast('Add stage failed: ' + e.message, 'error'); }
}
function plEditStage(pid, sid) {
  const c = plCache(pid);
  const s = c && c.stages.find(function (x) { return x.id === sid; });
  if (!s) return;
  showModal('Edit Stage',
    '<div class="form-group"><label>Name</label><input type="text" id="stName" value="' + escapeHtml(s.name || '') + '"></div>' +
    '<div class="form-group"><label>Position</label><input type="number" id="stPos" value="' + (s.position || 0) + '"></div>' +
    '<div class="form-group"><label>Probability %</label><input type="number" id="stProb" min="0" max="100" value="' + (s.probability || 0) + '"></div>' +
    '<div class="form-group"><label><input type="checkbox" id="stWon"' + (s.is_won ? ' checked' : '') + '> Won stage</label></div>' +
    '<div class="form-group"><label><input type="checkbox" id="stLost"' + (s.is_lost ? ' checked' : '') + '> Lost stage</label></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="plSaveStage(\'' + pid + '\',\'' + sid + '\')">Save</button>');
}
async function plSaveStage(pid, sid) {
  try {
    await API.patch('/pipelines/' + pid + '/stages/' + sid, {
      name: (document.getElementById('stName').value || '').trim() || null,
      position: parseInt(document.getElementById('stPos').value, 10),
      probability: parseInt(document.getElementById('stProb').value, 10),
      is_won: document.getElementById('stWon').checked,
      is_lost: document.getElementById('stLost').checked
    });
    closeModal(); toast('Stage updated', 'success'); loadPipelinesTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
function plDeleteStage(pid, sid) {
  confirmThen('Delete this stage? Deals on it stay on the pipeline.', function () {
    API.del('/pipelines/' + pid + '/stages/' + sid)
      .then(function () { toast('Stage deleted', 'success'); loadPipelinesTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
async function plQuickDeal() {
  try {
    const ps = famList(await API.get('/pipelines'), 'pipelines');
    if (!ps.length) { toast('Create a pipeline first', 'error'); switchTab('pipelines'); return; }
    const p = ps[0].pipeline || ps[0];
    switchTab('pipelines');
    plAddDeal(p.id);
  } catch (e) { toast(e.message, 'error'); }
}

async function plAddDeal(pid, presetStageId) {
  const plp = plCache(pid);
  const stageOpts = ((plp && plp.stages) || []).map(function (s) {
    return '<option value="' + s.id + '"' + (presetStageId === s.id ? ' selected' : '') + '>' + escapeHtml(s.name) + '</option>';
  }).join('');
  let opts = '<option value="">No contact</option>';
  try {
    const cs = famList(await API.get('/contacts'), 'contacts');
    cs.slice(0, 200).forEach(function (c) {
      const nm = c.name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
      opts += '<option value="' + c.id + '">' + escapeHtml(nm) + '</option>';
    });
  } catch (_) {}
  // The workspace's own companies feed the datalist. A name that is not on the list is allowed:
  // the deal writer find-or-creates it, so one company is never split across two spellings.
  let companyOpts = '';
  try {
    const cos = famList(await API.get('/companies'), 'companies');
    cos.slice(0, 200).forEach(function (c) {
      if (c && c.name) companyOpts += '<option value="' + escapeHtmlAttr(c.name) + '"></option>';
    });
  } catch (_) {}
  const cur = PL_CURRENCY || '';
  showModal('New Deal',
    '<div class="form-group"><label>Deal name</label><input type="text" id="dlName"></div>' +
    // WHERE THE DEAL CAME FROM (David, 2026-11-21): the workspace names its own sources, so a deal says
    // "Website Quote Form" without anyone retyping it, and the filter matches the same words.
    '<div class="form-group"><label>Source</label><select id="dlSource">' +
      '<option value="">Not recorded</option>' +
      ((window.PL_SOURCES || []).map(function (x) { return '<option value="' + escapeHtmlAttr(x) + '">' + escapeHtml(x) + '</option>'; }).join('')) +
    '</select></div>' +
    '<div class="form-group"><label>Contact <span class="config-desc">(a person already in the CRM)</span></label><select id="dlContact">' + opts + '</select></div>' +
    // A PERSON FIRST KNOWN THROUGH A DEAL (David, 2026-12-08): the form could only link a contact
    // that already existed, so a deal for somebody new left the deal unlinked and the person nowhere.
    // Name + email here creates the contact (idempotent on email) and links the deal to it.
    '<div class="form-group"><label>Or a new person <span class="config-desc">(name and email)</span></label>' +
      '<input type="text" id="dlNewName" placeholder="Full name" style="margin-bottom:6px">' +
      '<input type="email" id="dlNewEmail" placeholder="name@company.com"></div>' +
    '<div class="form-group"><label>Company</label>' +
      '<input type="text" id="dlCompany" list="dlCompanyList" placeholder="Pick an existing company or type a new one">' +
      '<datalist id="dlCompanyList">' + companyOpts + '</datalist></div>' +
    '<div class="form-group"><label>Stage</label><select id="dlStage">' + stageOpts + '</select></div>' +
    '<div class="form-group"><label>Value</label><input type="number" id="dlValue" step="0.01"></div>' +
    // Currency is chosen per deal from the real ISO list. It starts at the workspace default, which
    // is USD unless the workspace set another one — the standing default (David, 2026-11-20), so
    // there is always a code here and a first deal is never refused.
    '<div class="form-group"><label>Currency</label><select id="dlCur">' + plCurrencyOptions(cur) + '</select>' +
      (cur ? '' : '<div class="config-desc">Using the standing default currency, USD.</div>') + '</div>' +
    '<div class="form-group"><label>Exchange rate <span class="config-desc">(optional — 1 unit of this currency in ' +
      escapeHtml(PL_REPORTING || 'the reporting currency') + ')</span></label>' +
      '<input type="number" id="dlRate" step="0.00000001" placeholder="leave empty to use today\'s stored rate"></div>' +
    '<div class="form-group"><label>Owner</label><select id="dlOwner"><option value="">Unassigned</option>' +
      PL_TEAM.map(function (u) { return '<option value="' + u.id + '">' + escapeHtml(u.name) + '</option>'; }).join('') + '</select></div>' +
    '<div class="form-group"><label>Probability %</label><input type="number" id="dlProb" min="0" max="100"></div>' +
    '<div class="form-group"><label>Expected close</label><input type="date" id="dlClose"></div>' +
    '<div class="form-group"><label>Notes</label><textarea id="dlNotes" rows="3"></textarea></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="plCreateDeal(\'' + pid + '\')">Create</button>');
}
// The workspace's own deal sources, loaded once. Empty means the workspace named none, and the form
// simply offers "Not recorded" rather than inventing a list for somebody else's business.
let PL_SOURCES = null;
window.PL_SOURCES = [];
async function plLoadSources() {
  if (PL_SOURCES) return PL_SOURCES;
  PL_SOURCES = [];
  try {
    // The workspace's own settings, read with the workspace id from the session's own claim. An
    // account id is not guessed from the account list: the token says which workspace this is.
    var aid = '';
    try {
      var tk = localStorage.getItem('crm_token') || '';
      var payload = JSON.parse(atob((tk.split('.')[1] || '').replace(/-/g, '+').replace(/_/g, '/')));
      aid = payload.aid || payload.account_id || payload.tenant_id || '';
    } catch (_) {}
    if (aid) {
      const r = await API.get('/account/' + encodeURIComponent(aid) + '/settings');
      const list = (r && r.settings && r.settings.deal_sources) || [];
      if (Array.isArray(list)) PL_SOURCES = list.filter(function (x) { return typeof x === 'string' && x.trim(); });
    }
  } catch (e) { PL_SOURCES = []; }
  window.PL_SOURCES = PL_SOURCES || [];
  return PL_SOURCES;
}

async function plCreateDeal(pid) {
  const name = (document.getElementById('dlName').value || '').trim();
  if (!name) { toast('Deal name is required', 'error'); return; }
  const val = document.getElementById('dlValue').value;
  const prob = document.getElementById('dlProb').value;
  const body = {
    name: name,
    stage_id: document.getElementById('dlStage').value || null,
    contact_id: document.getElementById('dlContact').value || null,
    contact_name: (((document.getElementById('dlNewName') || {}).value) || '').trim() || null,
    contact_email: (((document.getElementById('dlNewEmail') || {}).value) || '').trim() || null,
    company_name: (((document.getElementById('dlCompany') || {}).value) || '').trim() || null,
    value: val === '' ? null : parseFloat(val),
    currency: (document.getElementById('dlCur').value || '').trim().toUpperCase() || null,
    exchange_rate: (function () {
      const r = ((document.getElementById('dlRate') || {}).value || '').trim();
      return r === '' ? null : parseFloat(r);
    })(),
    owner_id: document.getElementById('dlOwner').value || null,
    probability: prob === '' ? null : parseInt(prob, 10),
    expected_close_date: document.getElementById('dlClose').value || null,
    notes: (document.getElementById('dlNotes').value || '').trim() || null,
    source: ((document.getElementById('dlSource') || {}).value || '').trim() || null
  };
  try {
    await API.post('/deals', body);
    closeModal(); toast('Deal created', 'success'); loadPipelinesTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function plMoveDeal(pid, oppId, stageId) {
  // the <select> path and the drag-and-drop board share one implementation
  if (!stageId) return;
  plMoveDealAsync(pid, oppId, stageId).catch(function () {});
}

function plDeleteDeal(pid, oppId) {
  confirmThen('Delete this deal?', function () {
    API.del('/deals/' + oppId)
      .then(function () { toast('Deal deleted', 'success'); loadPipelinesTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

// ── stage automation hooks (entering a stage tags the deal, or runs a workflow) ───────────
async function plStageHooks(pid) {
  let hooks = [], tags = [], c = plCache(pid);
  let rules = [];
  try { hooks = (await API.get('/deals/stage-automations?pipeline_id=' + pid)).hooks || []; } catch (_) {}
  try { tags = famList(await API.get('/tags'), 'tags'); } catch (_) {}
  try { rules = (await API.get('/automation/rules')).rules || []; } catch (_) {}
  const stages = (c && c.stages) || [];
  const hookLabel = function (hk) {
    if (hk.action_kind === 'tag') return 'apply tag "' + escapeHtml(hk.tag_name || '') + '"';
    if (hk.action_kind === 'stop_automation') return 'stop automation "' + escapeHtml(hk.rule_name || hk.automation_rule_id || '') + '"';
    if (hk.action_kind === 'stop_sales_followup') return 'stop all sales follow-up';
    return 'run StageChanged workflow';
  };
  const rows = hooks.map(function (hk) {
    return '<div style="display:flex;gap:8px;align-items:center;padding:4px 0;border-bottom:1px solid var(--border)">' +
      '<strong style="flex:1">' + escapeHtml(hk.stage_name) + '</strong>' +
      '<span class="config-desc">' + hookLabel(hk) + '</span>' +
      '<button class="btn btn-ghost btn-xs" onclick="plDeleteHook(\'' + hk.id + '\',\'' + pid + '\')">✕</button></div>';
  }).join('') || '<div class="config-desc">No hooks yet. A hook runs when a deal ENTERS the stage.</div>';
  const stageOpts = stages.map(function (s) { return '<option value="' + s.id + '">' + escapeHtml(s.name) + '</option>'; }).join('');
  const tagOpts = tags.map(function (t) { return '<option value="' + t.id + '">' + escapeHtml(t.name) + '</option>'; }).join('');
  const ruleOpts = rules.map(function (r) { return '<option value="' + r.id + '">' + escapeHtml(r.name) + '</option>'; }).join('') || '<option value="">(no automations yet)</option>';
  showModal('Stage automation hooks',
    rows +
    '<h4 style="margin:14px 0 6px">Add a hook</h4>' +
    '<div class="form-group"><label>Stage</label><select id="plHookStage">' + stageOpts + '</select></div>' +
    '<div class="form-group"><label>Action</label><select id="plHookKind" onchange="plHookKindChanged()">' +
      '<option value="tag">Apply a tag</option><option value="workflow">Run the StageChanged workflow</option>' +
      '<option value="stop_automation">Stop an automation</option>' +
      '<option value="stop_sales_followup">Stop all sales follow-up</option></select></div>' +
    '<div class="form-group" id="plHookTagWrap"><label>Tag</label><select id="plHookTag">' + tagOpts + '</select></div>' +
    '<div class="form-group" id="plHookRuleWrap" style="display:none"><label>Automation to stop</label><select id="plHookRule">' + ruleOpts + '</select>' +
      '<small style="color:var(--text-secondary)">Entering this stage stops this automation for the deal\'s contact.</small></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary" onclick="plCreateHook(\'' + pid + '\')">Add hook</button>', true);
}

function plHookKindChanged() {
  const kind = (document.getElementById('plHookKind') || {}).value;
  const wrap = document.getElementById('plHookTagWrap');
  if (wrap) wrap.style.display = kind === 'tag' ? '' : 'none';
  const rw = document.getElementById('plHookRuleWrap');
  if (rw) rw.style.display = kind === 'stop_automation' ? '' : 'none';
}

async function plCreateHook(pid) {
  const stage_id = (document.getElementById('plHookStage') || {}).value;
  const action_kind = (document.getElementById('plHookKind') || {}).value;
  const tag_id = (document.getElementById('plHookTag') || {}).value || null;
  const automation_rule_id = (document.getElementById('plHookRule') || {}).value || null;
  if (!stage_id) { toast('Pick a stage', 'error'); return; }
  if (action_kind === 'tag' && !tag_id) { toast('Pick a tag', 'error'); return; }
  if (action_kind === 'stop_automation' && !automation_rule_id) { toast('Pick the automation to stop', 'error'); return; }
  try {
    await API.post('/deals/stage-automations', {
      stage_id: stage_id,
      action_kind: action_kind,
      tag_id: action_kind === 'tag' ? tag_id : null,
      automation_rule_id: action_kind === 'stop_automation' ? automation_rule_id : null
    });
    toast('Hook added', 'success');
    plStageHooks(pid);
  } catch (e) { toast('Hook failed: ' + e.message, 'error'); }
}

function plDeleteHook(id, pid) {
  confirmThen('Remove this stage automation? The stage stops tagging or starting it.', async function () {
    try { await API.del('/deals/stage-automations/' + id); plStageHooks(pid); }
    catch (e) { toast('Delete failed: ' + e.message, 'error'); }
  });
}

// ---------------------------------------------------------------- DRAG & DROP BOARD
// HTML5 native drag and drop: the card carries draggable="true", each stage column accepts a drop.
// `PL_DRAG` is the reliable payload (a JS variable); `dataTransfer` is set as well so a drop from a
// different tab or a synthetic event still resolves the deal.
let PL_DRAG = null;

function plBoard(p, stages, opps) {
  if (!stages.length) return '';
  const cols = stages.map(function (s) {
    const cards = opps.filter(function (o) { return o.stage_id === s.id; });
    return '<div class="pl-col" data-stage="' + s.id + '" data-pipeline="' + p.id + '"' +
        ' ondragover="plDragOver(event, this)" ondragleave="plDragLeave(this)"' +
        ' ondrop="plDrop(event, this, \'' + s.id + '\')"' +
        ' style="flex:1 1 220px;min-width:200px;background:var(--bg-secondary);border:1px dashed var(--border);border-radius:10px;padding:8px">' +
      '<div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">' +
        '<strong style="font-size:13px">' + fh(s.name) + (s.is_won ? ' 🏆' : '') + (s.is_lost ? ' ✕' : '') + '</strong>' +
        '<span><span class="badge badge-muted">' + cards.length + '</span> ' +
        '<button class="btn btn-ghost btn-xs" title="New deal on this stage" onclick="plAddDeal(\'' + p.id + '\',\'' + s.id + '\')">+</button></span>' +
      '</div>' +
      (cards.length ? cards.map(function (o) {
        // Click opens the deal; the drag handle is the same card, so a click after a drag is
        // suppressed by the browser's own click-cancel on dragend.
        return '<div class="pl-card" draggable="true" data-opp="' + o.id + '"' +
          ' onclick="plOpenDeal(\'' + o.id + '\')"' +
          ' ondragstart="plDragStart(event, \'' + p.id + '\', \'' + o.id + '\')" ondragend="plDragEnd(this)"' +
          ' style="background:var(--bg-primary,#16161a);border:1px solid var(--border);border-radius:8px;padding:8px;margin-bottom:6px;cursor:grab">' +
          '<div style="font-weight:600;font-size:13px">' + fh(o.name) +
            (o.external_ref ? ' <span class="badge badge-muted" title="Created by an outside system">API</span>' : '') + '</div>' +
          '<div style="color:var(--text-muted);font-size:12px">' +
            plMoney(o.value, o.currency) +
            (o.probability !== null && o.probability !== undefined ? ' · ' + o.probability + '%' : '') +
          '</div></div>';
      }).join('') : '<div style="color:var(--text-muted);font-size:12px;padding:6px">Drop a deal here</div>') +
    '</div>';
  }).join('');
  return '<div style="display:flex;gap:10px;overflow-x:auto;padding-bottom:6px;margin-bottom:14px">' + cols + '</div>';
}

function plDragStart(ev, pid, oid) {
  PL_DRAG = { pipelineId: pid, oppId: oid };
  try { ev.dataTransfer.setData('text/plain', oid); ev.dataTransfer.effectAllowed = 'move'; } catch (_) {}
  try { ev.currentTarget.style.opacity = '0.5'; } catch (_) {}
}

function plDragEnd(el) {
  try { el.style.opacity = '1'; } catch (_) {}
  PL_DRAG = null;
}

function plDragOver(ev, col) {
  ev.preventDefault();                       // without this the drop event never fires
  try { ev.dataTransfer.dropEffect = 'move'; } catch (_) {}
  col.style.borderColor = 'var(--primary,#6366f1)';
  col.style.background = 'rgba(99,102,241,0.08)';
}

function plDragLeave(col) {
  col.style.borderColor = 'var(--border)';
  col.style.background = 'var(--bg-secondary)';
}

function plDrop(ev, col, stageId) {
  ev.preventDefault();
  plDragLeave(col);
  const drag = PL_DRAG;
  let oid = drag ? drag.oppId : null;
  if (!oid) { try { oid = ev.dataTransfer.getData('text/plain'); } catch (_) {} }
  const pid = (drag && drag.pipelineId) || col.getAttribute('data-pipeline') || '';
  if (!oid || !pid) { toast('Nothing to move', 'error'); return; }
  plMoveDealAsync(pid, oid, stageId);
}

function plMoveDealAsync(pid, oppId, stageId) {
  if (!stageId) return Promise.resolve();
  // The deal writer's stage route (not the raw pipelines one) so the move also records the
  // stage clock, the history row, the timeline entry and any stage automation hook.
  return API.post('/deals/' + oppId + '/stage', { stage_id: stageId })
    .then(function (r) {
      const d = (r && r.deal) || {};
      toast(d.is_won ? 'Deal won' : (d.is_lost ? 'Deal lost' : 'Deal moved'), 'success');
      loadPipelinesTab();
      return r;
    })
    .catch(function (e) {
      toast('Move failed: ' + e.message, 'error');
      loadPipelinesTab();
      throw e;
    });
}

// ---- wiring overrides: replace the placeholder/fake renderers and loaders ----
TAB_RENDERERS['pipelines'] = pipelinesShell;
// The Deals tab opens the deals workspace itself (same screen, its own entry in the menu).

// ── DEAL CUSTOM FIELDS (2026-11-21) ───────────────────────────────────────────────────────────────
// GET/POST/PATCH/DELETE /api/deals/custom-fields has existed since the deal writer and had NO caller
// anywhere in this console: measured on a live account, the table held two fields ("Drop-off city",
// a date) that no screen would ever show. A deal field nobody can add or remove is a feature that
// only exists for the API.
var DLF = { rows: [] };

async function dlLoadFields() {
  const el = document.getElementById('dlFieldsWrap');
  if (!el) return;
  let rows = [];
  try {
    const d = await API.get('/deals/custom-fields');
    rows = (d && Array.isArray(d.fields)) ? d.fields : [];
  } catch (e) {
    el.innerHTML = card('Deal fields', '<p style="color:var(--text-secondary)">Could not read your deal fields: ' + escapeHtml(e.message || String(e)) + '</p>');
    return;
  }
  DLF.rows = rows;
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">The extra details this account records on a deal, beyond amount and stage — a drop-off city, a reference number, a date. Edit one to rename it, change its type or switch it off: values already recorded on deals are kept. Ask an AI agent for them by these keys.</p>' +
    '<div style="margin-bottom:10px"><button type="button" class="btn btn-primary btn-sm" data-dlf-add="1">+ Add a field</button></div>' +
    (rows.length
      ? dataTable(['Name', 'Key', 'Type', 'State', ''], rows.map(function (f) {
          return [
            '<strong>' + escapeHtml(f.label) + '</strong>',
            '<code>' + escapeHtml(f.key) + '</code>',
            escapeHtml(f.field_type || 'text'),
            f.is_active === false ? '<span class="badge badge-muted">off</span>' : '<span class="badge badge-success">on</span>',
            '<button type="button" class="btn btn-ghost btn-xs" data-dlf-edit="' + escapeHtmlAttr(String(f.id)) + '" data-dlf-label="' + escapeHtmlAttr(f.label) + '" data-dlf-type="' + escapeHtmlAttr(f.field_type || 'text') + '" data-dlf-active="' + (f.is_active === false ? '0' : '1') + '">Edit</button>' +
            '<button type="button" class="btn btn-ghost btn-xs" data-dlf-del="' + escapeHtmlAttr(String(f.id)) + '" data-dlf-label="' + escapeHtmlAttr(f.label) + '">Remove</button>'
          ];
        }), '')
      : '<p style="color:var(--text-secondary);font-size:13px">No deal fields yet. Most accounts add one or two — anything the amount and the stage cannot say.</p>');
  el.innerHTML = card('Deal fields', body);
}

function dlAddField() {
  showModal('Add a deal field',
    '<div class="form-group"><label>Name it</label><input type="text" id="dlfLabel" placeholder="Drop-off city" autofocus></div>' +
    '<div class="form-group"><label>Type</label><select id="dlfType">' +
      '<option value="text">Text</option><option value="number">Number</option>' +
      '<option value="money">Money</option><option value="date">Date</option>' +
      '<option value="select">Pick from a list</option><option value="checkbox">Yes / no</option></select></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">The key AI agents and imports use is made from the name, so it stays predictable.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="dlfSave">Add field</button>');
  document.getElementById('dlfSave').onclick = async function () {
    const label = (document.getElementById('dlfLabel').value || '').trim();
    const field_type = document.getElementById('dlfType').value;
    if (!label) { toast('Give the field a name first', 'error'); return; }
    try {
      await API.post('/deals/custom-fields', { label: label, field_type: field_type });
      closeModal(); toast('Field added', 'success'); dlLoadFields();
    } catch (e) { toast('Could not add it: ' + (e.message || e), 'error'); }
  };
}

async function dlEditField(id, label, fieldType, isActive) {
  // PATCH /api/deals/custom-fields/:id had no caller: a field could be added and removed but never
  // renamed, re-typed or switched off, so a typo was permanent and a retired field could only be
  // deleted (losing the values recorded against it). Same modal shape as "Add", one call different.
  const types = ['text', 'number', 'money', 'date', 'select', 'checkbox'];
  const opts = types.map(function (v) {
    return '<option value="' + v + '"' + (v === (fieldType || 'text') ? ' selected' : '') + '>' + v.charAt(0).toUpperCase() + v.slice(1) + '</option>';
  }).join('');
  showModal('Edit the deal field "' + label + '"',
    '<div class="form-group"><label>Name it</label><input type="text" id="dlfEditLabel" value="' + escapeHtmlAttr(label) + '"></div>' +
    '<div class="form-group"><label>Type</label><select id="dlfEditType">' + opts + '</select></div>' +
    '<div class="form-group"><label><input type="checkbox" id="dlfEditOn" style="width:auto"' + (isActive === '0' ? '' : ' checked') + '> Offered when someone edits a deal</label></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">The key agents use stays the same, so a rename never splits the recorded values. Switching a field off hides it from the deal form and keeps what was already recorded.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="dlfEditSave">Save changes</button>');
  document.getElementById('dlfEditSave').onclick = async function () {
    const newLabel = (document.getElementById('dlfEditLabel').value || '').trim();
    if (!newLabel) { toast('Give the field a name first', 'error'); return; }
    try {
      await API.patch('/deals/custom-fields/' + encodeURIComponent(id), {
        label: newLabel,
        field_type: document.getElementById('dlfEditType').value,
        is_active: document.getElementById('dlfEditOn').checked
      });
      closeModal(); toast('Field updated', 'success'); dlLoadFields();
    } catch (e) { toast('Could not save it: ' + (e.message || e), 'error'); }
  };
}

async function dlDeleteField(id, label) {
  if (!confirmThen('Remove the deal field "' + label + '"? Values already recorded on deals are left alone; the field stops appearing.')) return;
  try { await API.del('/deals/custom-fields/' + encodeURIComponent(id)); toast('Field removed', 'success'); dlLoadFields(); }
  catch (e) { toast('Could not remove it: ' + (e.message || e), 'error'); }
}

// ── LOST REASONS (2026-12-02) ────────────────────────────────────────────────────────
// GET/POST /api/deals/lost-reasons had a caller (the "Why was this deal lost?" picker) but
// PATCH/DELETE /api/deals/lost-reasons/:id had none: an account could add a reason and never
// rename a typo or retire one, so the picker grew a list nobody could curate.
var DLLR = { rows: [] };

async function dlLoadLostReasons() {
  const el = document.getElementById('dlLostWrap');
  if (!el) return;
  let rows = [];
  try {
    const d = await API.get('/deals/lost-reasons');
    rows = (d && Array.isArray(d.reasons)) ? d.reasons : [];
  } catch (e) {
    el.innerHTML = card('Lost reasons', '<p style="color:var(--text-secondary)">Could not read your lost reasons: ' + escapeHtml(e.message || String(e)) + '</p>');
    return;
  }
  DLLR.rows = rows;
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">The reasons offered when a deal is marked lost. Rename one to fix a typo; remove one you never use.</p>' +
    '<div style="margin-bottom:10px"><button type="button" class="btn btn-primary btn-sm" data-dllr-add="1">+ Add a reason</button></div>' +
    (rows.length
      ? dataTable(['Reason', 'State', ''], rows.map(function (r) {
          return [
            '<strong>' + escapeHtml(r.label) + '</strong>',
            r.is_active === false ? '<span class="badge badge-muted">off</span>' : '<span class="badge badge-success">on</span>',
            '<button type="button" class="btn btn-ghost btn-xs" data-dllr-rename="' + escapeHtmlAttr(String(r.id)) + '" data-dllr-label="' + escapeHtmlAttr(r.label) + '">Rename</button>' +
            '<button type="button" class="btn btn-ghost btn-xs" data-dllr-del="' + escapeHtmlAttr(String(r.id)) + '" data-dllr-label="' + escapeHtmlAttr(r.label) + '">Remove</button>'
          ];
        }), '')
      : '<p style="color:var(--text-secondary);font-size:13px">No lost reasons yet. The picker will offer "No reason" until you add one.</p>');
  el.innerHTML = card('Lost reasons', body);
}

function dlLostRename(id, label) {
  showModal('Rename this lost reason',
    '<div class="form-group"><label>Reason</label><input type="text" id="dllrLabel" value="' + escapeHtmlAttr(label) + '" autofocus></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="dllrSave">Save</button>');
  document.getElementById('dllrSave').onclick = async function () {
    const v = (document.getElementById('dllrLabel').value || '').trim();
    if (!v) { toast('Give the reason a name', 'error'); return; }
    try {
      await API.patch('/deals/lost-reasons/' + encodeURIComponent(id), { label: v });
      closeModal(); toast('Reason renamed', 'success'); dlLoadLostReasons();
    } catch (e) { toast('Could not rename it: ' + (e.message || e), 'error'); }
  };
}

function dlLostAdd() {
  showModal('Add a lost reason',
    '<div class="form-group"><label>Reason</label><input type="text" id="dllrNew" placeholder="Went with a competitor" autofocus></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="dllrAdd">Add</button>');
  document.getElementById('dllrAdd').onclick = async function () {
    const v = (document.getElementById('dllrNew').value || '').trim();
    if (!v) { toast('Give the reason a name', 'error'); return; }
    try {
      await API.post('/deals/lost-reasons', { label: v });
      closeModal(); toast('Reason added', 'success'); dlLoadLostReasons();
    } catch (e) { toast('Could not add it: ' + (e.message || e), 'error'); }
  };
}

async function dlLostDelete(id, label) {
  if (!confirmThen('Remove the lost reason "' + label + '"? Deals already marked lost keep the reason they recorded.')) return;
  try { await API.del('/deals/lost-reasons/' + encodeURIComponent(id)); toast('Reason removed', 'success'); dlLoadLostReasons(); }
  catch (e) { toast('Could not remove it: ' + (e.message || e), 'error'); }
}

document.addEventListener('click', function (ev) {
  const t = ev.target; if (!t || !t.closest) return;
  if (t.closest('[data-dllr-add]')) { ev.preventDefault(); dlLostAdd(); return; }
  const ren = t.closest('[data-dllr-rename]');
  if (ren) { ev.preventDefault(); dlLostRename(ren.getAttribute('data-dllr-rename'), ren.getAttribute('data-dllr-label')); return; }
  const del = t.closest('[data-dllr-del]');
  if (del) { ev.preventDefault(); dlLostDelete(del.getAttribute('data-dllr-del'), del.getAttribute('data-dllr-label')); return; }
});

document.addEventListener('click', function (ev) {
  const t = ev.target; if (!t || !t.closest) return;
  if (t.closest('[data-dlf-add]')) { ev.preventDefault(); dlAddField(); return; }
  const ed = t.closest('[data-dlf-edit]');
  if (ed) { ev.preventDefault(); dlEditField(ed.getAttribute('data-dlf-edit'), ed.getAttribute('data-dlf-label') || 'this field', ed.getAttribute('data-dlf-type') || 'text', ed.getAttribute('data-dlf-active') || '1'); return; }
  const del = t.closest('[data-dlf-del]');
  if (del) { ev.preventDefault(); dlDeleteField(del.getAttribute('data-dlf-del'), del.getAttribute('data-dlf-label') || 'this field'); }
});

TAB_RENDERERS['deals'] = pipelinesShell;

// The shell always renders the Deal fields and Lost reasons panels, so EVERY entry that opens it must
// fill them. Before this, only the Deals entry did: opening Pipelines & Deals from the Sales group
// left those two panels silently empty on the same screen (t_f621aa30).
TAB_LOADERS['pipelines'] = function () { loadPipelinesTab(); dlLoadFields(); dlLoadLostReasons(); };
TAB_LOADERS['deals'] = function () { loadPipelinesTab(); dlLoadFields(); dlLoadLostReasons(); };

// ── Deals (opportunities) CSV — the export's own header names round-trip ────
// The backend has carried GET /api/csv/export/opportunities and POST
// /api/csv/import/opportunities since 2026-10-02, but this console called neither: an account could
// export its CONTACTS and never its deals, and an export you cannot re-import is a backup you cannot
// restore. Both go through the SAME ctCsvFetch helper as the contacts pair (raw fetch + the tenant's
// bearer token), and the importer resolves the export's own column names — name, contact, company,
// pipeline, stage, value, probability, expected_close — so no mapping dialog is needed. A row needs a
// name; pipeline and stage fall back to the workspace's first pipeline that has a stage.
let PL_CSV_PENDING = null;

function plCsvImportPick() {
  let inp = document.getElementById('plCsvFile');
  if (!inp) {
    inp = document.createElement('input');
    inp.type = 'file';
    inp.accept = '.csv,text/csv';
    inp.id = 'plCsvFile';
    inp.style.display = 'none';
    document.body.appendChild(inp);
    inp.addEventListener('change', function () {
      if (inp.files && inp.files[0]) plCsvPreview(inp.files[0]);
    });
  }
  inp.value = '';
  inp.click();
}

async function plCsvPreview(file) {
  PL_CSV_PENDING = null;
  showModal('Import deals from CSV',
    '<div id="plCsvBody"><div class="loading-wrap"><div class="spinner"></div> Reading ' +
      escapeHtml(file.name) + '...</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="plCsvGo" disabled onclick="plCsvImport()">Import deals</button>');
  const body = document.getElementById('plCsvBody');
  const fd = new FormData();
  fd.append('file', file);
  let d;
  try {
    d = await (await ctCsvFetch('preview', { method: 'POST', body: fd })).json();
  } catch (e) {
    if (body) body.innerHTML = icErr('Could not read the CSV', e.message);
    return;
  }
  const headers = (d && d.headers) || [];
  const sample = (d && d.sample_rows) || [];
  const KNOWN = ['name', 'contact', 'company', 'pipeline', 'stage', 'value', 'probability',
                 'expected_close', 'expected_close_date', 'created_at'];
  let chips = '';
  headers.forEach(function (h) {
    const ok = KNOWN.indexOf(String(h || '').toLowerCase().trim()) >= 0;
    chips += '<span class="badge ' + (ok ? 'badge-success' : 'badge-muted') +
      '" style="margin:2px;display:inline-block">' + escapeHtml(h) + (ok ? '' : ' (ignored)') + '</span>';
  });
  let table = '';
  if (sample.length) {
    table = '<div class="table-wrap" style="margin-top:12px"><table><thead><tr>' +
      headers.map(function (h) { return '<th>' + escapeHtml(h) + '</th>'; }).join('') +
      '</tr></thead><tbody>' +
      sample.map(function (r) {
        return '<tr>' + headers.map(function (_, i) {
          return '<td>' + escapeHtml(r[i] || '') + '</td>';
        }).join('') + '</tr>';
      }).join('') + '</tbody></table></div>';
  }
  const hasName = headers.some(function (h) { return String(h || '').toLowerCase().trim() === 'name'; });
  PL_CSV_PENDING = hasName ? file : null;
  if (body) {
    body.innerHTML =
      '<p style="margin:0 0 8px">Each row becomes a deal. A row needs a <strong>name</strong>; the ' +
      'pipeline and stage come from the file when it names them, otherwise from your first pipeline.</p>' +
      '<div>' + chips + '</div>' + table +
      (hasName ? '' : '<p style="color:var(--danger,#b91c1c);margin:12px 0 0">This file has no ' +
        '<strong>name</strong> column, so every row would be skipped. Export deals first to see the ' +
        'columns this importer expects.</p>');
  }
  const go = document.getElementById('plCsvGo');
  if (go) go.disabled = !PL_CSV_PENDING;
}

async function plCsvImport() {
  if (!PL_CSV_PENDING) return;
  const body = document.getElementById('plCsvBody');
  if (body) body.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Importing deals...</div>';
  const fd = new FormData();
  fd.append('file', PL_CSV_PENDING);
  let d;
  try {
    d = await (await ctCsvFetch('import/opportunities', { method: 'POST', body: fd })).json();
  } catch (e) {
    if (body) body.innerHTML = icErr('Import failed', e.message);
    return;
  }
  closeModal();
  PL_CSV_PENDING = null;
  const imported = (d && d.imported) || 0;
  const skipped = (d && d.skipped) || 0;
  toast('Imported ' + imported + ' deal' + (imported === 1 ? '' : 's') +
    (skipped ? ' (' + skipped + ' skipped)' : ''), skipped ? 'info' : 'success');
  if (skipped && d && d.errors && d.errors.length) {
    console.warn('Deal import skipped rows:', d.errors.slice(0, 20));
  }
  loadPipelinesTab();
}

async function csvExportDeals() {
  try {
    const res = await ctCsvFetch('export/opportunities');
    const blob = await res.blob();
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'deals_export.csv';
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(function () { URL.revokeObjectURL(a.href); }, 2000);
    toast('Deals exported', 'success');
  } catch (e) {
    toast('Export failed: ' + e.message, 'error');
  }
}