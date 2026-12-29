/* CoreSwift console module: billing
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ── Features & Plans: per-plan feature toggles ───────────────────────────────
// Source of truth is GET /api/billing/plans/registry (the same 21-key registry the
// server enforces). The server denies with 402 when a plan's flag is explicitly false;
// an ABSENT key means allowed.
let FP_DATA = null;

// CARD 19 — the per-plan ceiling on booking calendars, read and written through the admin API.
async function loadPlanCalendarLimits() {
  const wrap = document.getElementById('planCalWrap');
  if (!wrap) return;
  try {
    const d = await API.get('/admin/plan-capacity');
    const plans = (d && d.plans) || [];
    if (!plans.length) { wrap.innerHTML = '<div style="padding:12px;color:var(--text-muted)">No plan capacity rows.</div>'; return; }
    let h = '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;min-width:520px">' +
      '<thead><tr><th style="text-align:left;padding:10px;border-bottom:2px solid var(--border,#333)">Plan</th>' +
      '<th style="text-align:left;padding:10px;border-bottom:2px solid var(--border,#333)">Booking calendars allowed</th></tr></thead><tbody>';
    plans.forEach(p => {
      const v = (p.max_calendars === null || p.max_calendars === undefined) ? '' : String(p.max_calendars);
      h += '<tr><td style="padding:10px;border-bottom:1px solid var(--border,#2a2a2a)"><strong>' + escapeHtml(p.plan_slug) + '</strong></td>' +
        '<td style="padding:10px;border-bottom:1px solid var(--border,#2a2a2a)">' +
        '<input type="number" min="0" step="1" value="' + v + '" placeholder="no limit" data-plan="' + escapeHtml(p.plan_slug) + '" style="width:120px;padding:6px 8px"> ' +
        '<button class="btn btn-sm" onclick="savePlanCalendarLimit(\'' + escapeHtml(p.plan_slug) + '\')">Save</button>' +
        '<span id="planCalMsg_' + escapeHtml(p.plan_slug) + '" style="margin-left:8px;font-size:12px"></span></td></tr>';
    });
    h += '</tbody></table></div>';
    wrap.innerHTML = h;
  } catch (e) {
    wrap.innerHTML = '<div style="padding:12px;color:var(--text-muted)">' + escapeHtml(e.message || 'could not read the plan limits') + '</div>';
  }
}
async function savePlanCalendarLimit(slug) {
  const box = document.querySelector('#planCalWrap input[data-plan="' + slug + '"]');
  const msg = document.getElementById('planCalMsg_' + slug);
  if (!box) return;
  const raw = String(box.value || '').trim();
  // Empty box = NO CEILING: sent as null so the door stores "unlimited", not zero.
  const value = raw === '' ? null : parseInt(raw, 10);
  if (value !== null && (isNaN(value) || value < 0)) {
    if (msg) { msg.style.color = 'var(--error,#e5484d)'; msg.textContent = 'A count of 0 or more, or empty for no limit.'; }
    return;
  }
  try {
    await API.call('PUT', '/admin/plan-capacity/' + encodeURIComponent(slug), { max_calendars: value });
    if (msg) { msg.style.color = 'var(--success,#16a34a)'; msg.textContent = value === null ? 'Saved — no limit.' : ('Saved — ' + value + ' allowed.'); }
  } catch (e) {
    if (msg) { msg.style.color = 'var(--error,#e5484d)'; msg.textContent = e.message || 'could not save'; }
  }
}

async function loadFeatureMatrix() {
  const wrap = document.getElementById('fpWrap');
  if (!wrap) return;
  try {
    const d = await API.get('/billing/plans/registry');
    FP_DATA = d;
    const plans = d.plans || [], feats = d.features || [];
    if (!plans.length || !feats.length) {
      wrap.innerHTML = '<div style="padding:20px;color:var(--text-muted)">Registry returned no plans or no features.</div>';
      return;
    }
    let h = '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;min-width:820px">' +
      '<thead><tr><th style="text-align:left;padding:10px;border-bottom:2px solid var(--border,#333)">Feature</th>';
    plans.forEach(p => {
      h += '<th style="text-align:center;padding:10px;border-bottom:2px solid var(--border,#333)">' +
           escapeHtml(p.name || p.slug) + '</th>';
    });
    h += '</tr></thead><tbody>';
    feats.forEach(f => {
      h += '<tr><td style="padding:10px;border-bottom:1px solid var(--border,#2a2a2a)">' +
        '<strong>' + escapeHtml(f.label) + '</strong><br>' +
        '<span style="color:var(--text-muted);font-size:12px">' + escapeHtml(f.key) +
        ' &middot; ' + escapeHtml(f.module) + '</span></td>';
      plans.forEach(p => {
        const v = (p.features || {})[f.key];
        const on = v === true;
        h += '<td style="text-align:center;padding:10px;border-bottom:1px solid var(--border,#2a2a2a)">' +
          '<input type="checkbox" style="width:18px;height:18px;cursor:pointer"' +
          ' data-kind="feature" data-plan="' + escapeHtml(p.id) + '" data-slug="' + escapeHtml(p.slug) + '"' +
          ' data-key="' + escapeHtml(f.key) + '"' + (on ? ' checked' : '') +
          ' onchange="toggleFeature(this)" title="' +
          (v === undefined ? 'not set on this plan (refused until set)' : (on ? 'enabled' : 'disabled')) + '">' +
          (v === undefined ? '<div style="font-size:11px;color:var(--text-muted)">unset</div>' : '') +
          '</td>';
      });
      h += '</tr>';
    });
    h += '</tbody></table></div>' +
      '<p style="color:var(--text-secondary);margin-top:14px;max-width:820px">' +
      'A <strong>ticked</strong> box grants the capability to every workspace on that plan. An ' +
      '<strong>unset</strong> box means the plan carries no entry at all, and the server <em>refuses</em> ' +
      'it (fail-closed) — so the sentence a company gets and the box you tick always agree. ' +
      'Changes save immediately and apply to the next request.</p>';

    // WHOLE MODULES (David, 2026-11-30). The client portal is sold as a MODULE, and a features-only
    // matrix had no box for it at all. Each module row writes `plan_modules.enabled` through the
    // admin endpoint — the same row `module_registry::resolve` reads — so this is the control that
    // actually hands "this feature" to "whatever plan I want".
    const mods = d.modules || [];
    if (mods.length) {
      let mh = '<h3 style="margin:22px 0 8px">Modules</h3>' +
        '<p style="color:var(--text-secondary);margin:0 0 10px;max-width:820px">A module is a whole ' +
        'capability (for example the client portal). Ticking it here sells it on that plan.</p>' +
        '<div style="overflow:auto"><table style="width:100%;border-collapse:collapse;min-width:820px">' +
        '<thead><tr><th style="text-align:left;padding:10px;border-bottom:2px solid var(--border,#333)">Module</th>';
      plans.forEach(p => {
        mh += '<th style="text-align:center;padding:10px;border-bottom:2px solid var(--border,#333)">' +
              escapeHtml(p.name || p.slug) + '</th>';
      });
      mh += '</tr></thead><tbody>';
      mods.forEach(m => {
        mh += '<tr><td style="padding:10px;border-bottom:1px solid var(--border,#2a2a2a)">' +
          '<strong>' + escapeHtml(m.label) + '</strong><br>' +
          '<span style="color:var(--text-muted);font-size:12px">' + escapeHtml(m.key) + '</span></td>';
        plans.forEach(p => {
          const v = (m.plans || {})[p.slug];
          const on = v === true;
          mh += '<td style="text-align:center;padding:10px;border-bottom:1px solid var(--border,#2a2a2a)">' +
            '<input type="checkbox" style="width:18px;height:18px;cursor:pointer"' +
            ' data-kind="module" data-slug="' + escapeHtml(p.slug) + '"' +
            ' data-key="' + escapeHtml(m.key) + '"' + (on ? ' checked' : '') +
            ' onchange="toggleFeature(this)" title="' +
            (v === undefined ? 'not set on this plan (refused until set)' : (on ? 'enabled' : 'disabled')) + '">' +
            (v === undefined ? '<div style="font-size:11px;color:var(--text-muted)">unset</div>' : '') +
            '</td>';
        });
        mh += '</tr>';
      });
      mh += '</tbody></table></div>';
      h = mh + h;
    }
    wrap.innerHTML = h + fpPayInstructionsSection();
    fpLoadPayInstructions();
  } catch (e) {
    wrap.innerHTML = '<div style="padding:20px;color:var(--danger,#f66)">Could not load the registry: ' +
      escapeHtml(e.message) + '</div>';
  }
}

// A plan's payment door is its PROCESSOR, not a pasted page (kanban t_d1a19cf8). The editor lives on
// ONE screen — the admin console's Plans & Billing → "Payment processor per plan".
// ── (retired) Payment page per plan ───────────────────────────────────────────────────────


// How customers pay you — the operator's own money instructions (2026-11-27) ─────────────────
// GET|PUT /api/admin/billing-settings has been live since the fleet-parity work, and on this
// install it is the ONLY way a buyer can be told how to send money: there is no card till, and
// measured 2026-11-27 every hosted payment page was cleared (readiness: can_sell=false, 4 of 4
// paid plans reason=no_link). No control on this console reached the route — a backend the
// operator could not use. The words saved here are published on the anonymous price list and in
// the customer's plan ladder under "How to pay for a paid plan".
function fpPayInstructionsSection() {
  return '<div style="margin-top:26px;max-width:980px">' +
    '<h3 style="margin:0 0 6px">How clients pay you</h3>' +
    '<p style="color:var(--text-secondary);margin:0 0 14px;font-size:13px">' +
    'While a plan has no payment page, these are the only payment instructions a buyer sees: they ' +
    'are published on your public price list and shown in the client’s plan ladder under ' +
    '<strong>How to pay for a paid plan</strong>. Put your real details here (bank transfer, Zelle, ' +
    'cheque, an invoice address); you switch the workspace onto the plan once the money lands.</p>' +
    '<textarea id="fpPayInstr" rows="4" style="width:100%;padding:10px;border:1px solid var(--border,#333);' +
    'border-radius:6px;background:transparent;color:inherit;font-family:inherit;box-sizing:border-box" ' +
    'placeholder="e.g. Pay by Zelle to billing@yourcompany.com and reply to this request with the reference."></textarea>' +
    '<div style="display:flex;gap:10px;align-items:center;margin-top:8px;flex-wrap:wrap">' +
    '<button class="btn btn-primary btn-sm" id="fpPayInstrSave">Save instructions</button>' +
    '<span id="fpPayInstrState" style="font-size:12px;color:var(--text-secondary)">Loading…</span></div>' +
    '</div>';
}

function fpLoadPayInstructions() {
  const box = document.getElementById('fpPayInstr');
  const st = document.getElementById('fpPayInstrState');
  const btn = document.getElementById('fpPayInstrSave');
  if (!box || !btn) return;
  API.get('/admin/billing-settings').then(function (d) {
    box.value = (d && d.payment_instructions) || '';
    if (st) {
      st.textContent = d && d.payment_instructions_set
        ? ('Saved. Buyers read these words. Up to ' + (d.max_length || '') + ' characters.')
        : 'Nothing is shown to a buyer until this is filled in.';
    }
  }).catch(function (e) {
    if (st) {
      st.style.color = '#dc2626';
      st.textContent = 'Could not load: ' + (e && e.message ? e.message : e);
    }
  });
  btn.addEventListener('click', async function () {
    btn.disabled = true;
    if (st) { st.style.color = 'var(--text-secondary)'; st.textContent = 'Saving…'; }
    try {
      const d = await API.put('/admin/billing-settings', { payment_instructions: box.value });
      const saved = (d && d.payment_instructions) || '';
      box.value = saved;
      if (st) {
        st.style.color = '#16a34a';
        st.textContent = saved
          ? 'Saved. Buyers now read these instructions on their plan ladder.'
          : 'Cleared. Buyers see no payment instructions.';
      }
    } catch (e) {
      if (st) {
        st.style.color = '#dc2626';
        st.textContent = 'Could not save: ' + (e && e.message ? e.message : e);
      }
    } finally {
      btn.disabled = false;
    }
  });
}


async function toggleFeature(el) {
  const planId = el.dataset.plan, slug = el.dataset.slug, key = el.dataset.key;
  const kind = el.dataset.kind || 'feature';
  const on = el.checked;
  el.disabled = true;
  try {
    // THE ROW THE GATE READS, through the admin endpoint that writes it (David, 2026-11-30).
    // It used to PATCH `plans.features` — a legacy jsonb blob `module_registry::resolve` no longer
    // reads — so the box moved and nothing else did. A feature writes `plan_module_features`, a
    // module writes `plan_modules`; both are what the door checks on the next request.
    if (kind === 'module') {
      await API.post('/admin/plans/' + encodeURIComponent(slug) + '/modules', { module_key: key, enabled: on });
    } else {
      await API.post('/admin/plans/' + encodeURIComponent(slug) + '/features', { feature_key: key, enabled: on });
    }
    toast(key + ' turned ' + (on ? 'ON' : 'OFF') + ' for ' + slug, 'success');
    await loadFeatureMatrix();
  } catch (e) {
    el.checked = !on;
    toast('Save failed: ' + e.message, 'error');
  } finally {
    el.disabled = false;
  }
}

// ── One workspace: the per-workspace override (David, 2026-11-30) ────────────────────────────
// The list is the SERVER's resolution (`GET /api/admin/tenants/:id/entitlements`), not a second
// opinion drawn here: the state shown is the state the door will answer with, and the source says
// WHY (override, plan module, plan feature, or no plan at all).
let ENT_TENANTS = [];

async function loadEntTenantOptions() {
  const sel = document.getElementById('entTenant');
  if (!sel) return;
  if (!ENT_TENANTS.length) {
    try {
      const d = await API.get('/admin/tenants');
      ENT_TENANTS = (d && d.tenants) || [];
    } catch (_) { ENT_TENANTS = []; }
  }
  sel.innerHTML = '<option value="">— pick a workspace —</option>' + ENT_TENANTS.map(function (t) {
    return '<option value="' + escapeHtmlAttr(t.id) + '">' + escapeHtml(t.name || t.slug || t.id) + '</option>';
  }).join('');
}

async function loadEntitlements() {
  const sel = document.getElementById('entTenant');
  const box = document.getElementById('entList');
  const ref = document.getElementById('entResolved');
  if (!sel || !box) return;
  const id = sel.value;
  if (!id) { box.textContent = 'Pick a workspace to see what it is entitled to.'; if (ref) ref.textContent = ''; return; }
  box.textContent = 'Loading…';
  try {
    const d = await API.get('/admin/tenants/' + encodeURIComponent(id) + '/entitlements');
    const ents = d.entitlements || [];
    // One row per key, de-duplicated (a key registered as both module and feature answers twice).
    const seen = {};
    const rows = [];
    ents.forEach(function (e) {
      if (seen[e.key]) return;
      seen[e.key] = true;
      rows.push(e);
    });
    // The capability this work is about is always first, whether or not the server lists it.
    rows.sort(function (a, b) {
      if (a.key === 'client_portal') return -1;
      if (b.key === 'client_portal') return 1;
      return a.key.localeCompare(b.key);
    });
    box.innerHTML =
      '<div class="form-hint" style="margin-bottom:8px">Plan: <strong>' +
        escapeHtml(planLine(d)) +
      '</strong></div>' +
      '<table style="width:100%;border-collapse:collapse">' +
      rows.map(function (e) {
        return '<tr><td style="padding:6px 8px;border-bottom:1px solid var(--border,#2a2a2a)">' +
            '<strong title="' + escapeHtmlAttr(e.key) + '">' + escapeHtml(plainKey(e.key)) + '</strong>' +
            '<span style="color:var(--text-muted);font-size:12px"> &middot; ' + escapeHtml(plainSource(e.source)) + '</span></td>' +
          '<td style="padding:6px 8px;border-bottom:1px solid var(--border,#2a2a2a);text-align:right">' +
            (e.enabled ? '<span style="color:#16a34a">granted</span>' : '<span style="color:#dc2626">refused</span>') + '</td>' +
          '<td style="padding:6px 8px;border-bottom:1px solid var(--border,#2a2a2a);text-align:right">' +
            (e.source === 'tenant_override'
              ? '<button class="btn btn-ghost btn-xs" onclick="setOverride(\'' + id + '\',\'' + escapeHtmlAttr(e.key) + '\',null)">Clear override</button>'
              : (e.enabled
                  ? '<button class="btn btn-ghost btn-xs" onclick="setOverride(\'' + id + '\',\'' + escapeHtmlAttr(e.key) + '\',false)">Refuse</button>'
                  : '<button class="btn btn-secondary btn-xs" onclick="setOverride(\'' + id + '\',\'' + escapeHtmlAttr(e.key) + '\',true)">Grant</button>')) +
          '</td></tr>';
      }).join('') + '</table>';
    const resolved = document.getElementById('entResolved');
    if (resolved) {
      resolved.textContent = rows.length
        ? rows.length + ' registered key(s). “no plan” grants every key; an explicit override always wins over the plan.'
        : 'The catalogue returned no keys.';
    }
  } catch (e) {
    box.textContent = 'Could not load entitlements: ' + e.message;
  }
}
async function setOverride(tenantId, key, enabled) {
  try {
    // `enabled === null` is the CLEAR arm: the override is deleted and the plan decides again.
    const body = { feature_key: key, enabled: enabled === null ? false : enabled };
    if (enabled === null) body.clear = true;
    const d = await API.post('/admin/tenants/' + encodeURIComponent(tenantId) + '/overrides', body);
    const r = (d && d.resolved) || {};
    toast(plainKey(key) + ' ' + (r.enabled ? 'granted' : 'refused') + ' for this workspace (' + plainSource(r.source) + ')', 'success');
    await loadEntitlements();
  } catch (e) {
    toast('Override failed: ' + e.message, 'error');
  }
}

// ===== ACCOUNT USAGE (GET /api/auth/me/usage) =====
// Server-side counts for the tenant. The endpoint existed for months with no caller.
async function loadUsage() {
  const el = document.getElementById('userUsage');
  if (!el || !STATE.token) return;
  try {
    const u = await API.get('/auth/me/usage');
    // `industries` is the count the Industries tab's own gate enforces (same expression,
    // server-side), so this line and that panel can never disagree.
    //
    // Contacts carry the plan's CEILING (kanban t_3e3965fc). The ceiling is a hard stop only where
    // the TENANT adds a contact (this console, CSV import) — a lead another app captured keeps
    // landing either way — so an account over its ceiling is a normal state, and this readout is
    // where its owner is told. `contacts_limit` is absent from a server that predates the field, so
    // fall back to the bare count rather than printing `undefined`.
    const contacts = (u.contacts || 0);
    const hasCeiling = (typeof u.contacts_limit === 'number');
    const over = (u.contacts_over_limit === true);
    // Every count on this line agrees with its noun. The tickets arm below has always done this;
    // the rest of the line printed "1 users" for every workspace — i.e. every workspace at signup.
    const cnt = (n, one, many) => Number(n || 0) + ' ' + (Number(n || 0) === 1 ? one : many);
    const contactsTxt = hasCeiling
      ? (contacts + '/' + u.contacts_limit + ' ' + (Number(u.contacts_limit) === 1 ? 'contact' : 'contacts'))
      : cnt(contacts, 'contact', 'contacts');
    // The help desk's readout (kanban t_969f576a, decision (a)). The public intake is NOT plan-gated
    // while the ticket queue IS, so an account without Support tickets can collect real customer
    // requests its own queue refuses to open. `support_intake_unreadable` is that state, and it is
    // decided server-side by the SAME resolve the gate enforces. Zero tickets prints nothing.
    const tk = (u.tickets || 0);
    const tkUnreadable = (u.support_intake_unreadable === true);
    const tkTxt = (tk > 0)
      ? (' · ' + tk + (tk === 1 ? ' ticket' : ' tickets') + (tkUnreadable ? ' ⚠ cannot open' : ''))
      : '';
    el.textContent = 'Usage: ' + contactsTxt + (over ? ' ⚠ over plan limit' : '') + ' · ' + cnt(u.users, 'user', 'users') + ' · ' + cnt(u.pipelines, 'pipeline', 'pipelines') + ' · ' + cnt(u.industries, 'industry', 'industries') + tkTxt;
    el.style.color = (over || tkUnreadable) ? 'var(--warning,#f59e0b)' : '';
    renderPlanNotices(u, over);
  } catch (_) { el.textContent = 'Usage: unavailable'; }
}

// Plan notices on the Dashboard — ONE composer, because both notices share the same slot.
//
// 1. The contact ceiling: it refuses a contact the TENANT adds, while a lead a sibling app already
//    captured is still accepted (capture-over-ceiling, kanban t_3e3965fc), so an account can sit
//    above its ceiling and has to be told.
// 2. The help desk's PUBLIC INTAKE (kanban t_969f576a, decision (a)): the intake arms are NOT
//    plan-gated while the ticket queue IS, so an account whose plan excludes Support tickets can
//    collect customer requests it cannot read. The decision was to keep accepting them — the caller
//    is the workspace's OWN customer, and refusing would lose the request outright — and to end the
//    silence instead, which is what this notice does.
// Both are driven by the SAME GET /api/auth/me/usage readout the dropdown renders, so a notice can
// never disagree with the number the gate enforces; each clears itself when its state goes away.
function renderPlanNotices(u, over) {
  const el = document.getElementById('dashboardExtra');
  if (!el) return;
  let html = '';
  if (over) {
    html += card('⚠ Over your plan\u2019s contact limit',
      '<p style="color:var(--text-secondary);margin-bottom:10px">This account holds <strong>' + (u.contacts || 0) + ' of ' + u.contacts_limit + '</strong> contacts. Leads captured by your connected apps keep arriving, so the count can pass the limit — but a new contact you add here, or by CSV import, is refused until the workspace is under the limit or on a bigger plan.</p>',
      '<button class="btn btn-primary btn-sm" onclick="switchTab(&#39;billing&#39;)">💳 See plans</button>');
  }
  if (u.support_intake_unreadable === true) {
    const n = (u.tickets || 0);
    html += card('⚠ Client requests you cannot open',
      '<p style="color:var(--text-secondary);margin-bottom:10px">This account is holding <strong>' + n + (n === 1 ? ' client request' : ' client requests') + '</strong> in a support queue this plan refuses to open. The intake is not plan-gated, so requests keep arriving through the 💬 <strong>My Support</strong> portal and the embed widget — nothing is lost. They appear in <strong>Support Tickets</strong> as soon as the plan includes it.</p>',
      '<button class="btn btn-primary btn-sm" onclick="switchTab(&#39;billing&#39;)">💳 See plans</button>');
  }
  el.innerHTML = html;
}

// ===== BILLING: SUBSCRIPTION =====
// ===== BILLING: YOUR BILL (kanban t_5d1d6d31) =====
// Inbox is a STANDALONE $1/mo door, not an add-on: upgrading to a CRM plan ENDS the $1 line in
// the same action, so a customer is never billed $30 and never holds two subscriptions.
// GET /api/billing/summary is the ONE read behind this card — the amount due comes from the plan
// the workspace is on; "your $1 ended" comes from the append-only ledger the database keeps, where
// a partial unique index makes more than one OPEN line physically impossible.
function planLabel(slug) {
  const s = String(slug || '');
  return s ? s.charAt(0).toUpperCase() + s.slice(1) : '';
}

// A stored period end that is already in the PAST must never be printed as an upcoming event.
// Measured 2026-11-19: every workspace whose paid period had ended was told "The next charge is on
// <a date two weeks ago>" — the sentence asserts a future the calendar has already passed.
function periodEndInPast(iso) {
  if (!iso) return false;
  const t = new Date(iso).getTime();
  if (isNaN(t)) return false;
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  return t < today.getTime();
}
function periodEndDate(iso) {
  try { return iso ? new Date(iso).toLocaleDateString() : ''; } catch (e) { return ''; }
}

// ── YOUR PLAN REQUESTS ON THE BILLING SCREEN (2026-11-30) ────────────────────────────────────────
// A customer who pressed "Request this plan" was told it reached the team, and the ask became a
// row in the operator's queue (POST /api/v1/plan-requests) — but the screen they land on said
// nothing, so a buyer on Free had no way to tell whether their ask survived, and pressing again
// is what they did. The upgrade modal already read the rows back; this paints the same rows,
// in plain words, under the bill. The server scopes them on the session's own claim, so nothing
// here can show another workspace's asks. A failed read paints NOTHING: a network blip must
// never look like "your request is gone".
async function loadMyPlanRequests() {
  const el = document.getElementById('myPlanRequests');
  if (!el) return;
  let items = [];
  try {
    const d = await API.get('/v1/plan-requests');
    items = (d && Array.isArray(d.items)) ? d.items : [];
  } catch (e) { el.innerHTML = ''; return; }
  if (!items.length) { el.innerHTML = ''; return; }
  const words = {
    open: 'with our team \u2014 nothing has been charged',
    contacted: 'we have been in touch about it',
    closed: 'finished; ask again if you still want it',
    withdrawn: 'you withdrew this ask\u2014nothing was charged'
  };
  const when = function (iso) {
    try { return iso ? new Date(iso).toLocaleDateString() : ''; } catch (e) { return ''; }
  };
  const rows = items.slice(0, 3).map(function (it) {
    const name = it.plan_name || it.plan_slug || 'a plan';
    // A request the customer withdrew is CLOSED in the store (the status vocabulary has no
    // separate word), but it is not the same thing as an ask our team finished — the row carries
    // `withdrawn` from its own custom_fields, so the sentence says what really happened.
    const state = (it.state === 'closed' && it.withdrawn) ? words.withdrawn : (words[it.state] || 'with our team');
    const asked = when(it.created_at);
    // TAKE IT BACK (2026-12-10). Asking used to be one-way: a customer who changed their mind had
    // no control, and an ask nobody wanted could still be seated by our team. Only an ask that is
    // still with us can be withdrawn; the server re-checks that itself.
    const takeBack = (it.state === 'open')
      ? ' <button class="btn btn-ghost btn-xs" data-withdraw-plan-request="' + escapeHtml(String(it.id || ''))
        + '" onclick="withdrawPlanRequest(this.dataset.withdrawPlanRequest)">Withdraw</button>'
      : '';
    return '<li data-plan-request-state="' + escapeHtml(String(it.state || '')) + '"><strong>'
      + escapeHtml(name) + '</strong> \u2014 ' + escapeHtml(state)
      + (asked ? ' (asked ' + escapeHtml(asked) + ')' : '') + takeBack + '</li>';
  }).join('');
  el.innerHTML = card('Your plan requests',
    '<ul style="margin:0;padding-left:18px">' + rows + '</ul>'
    + '<p class="config-desc" style="margin-top:10px">Your plan does not change until our team '
    + 'switches it, and asking charges nothing. To ask for another plan, press <strong>Request this plan</strong> on its card in the plan list.</p>');
}

/* Withdraw your own plan request (2026-12-10). The server refuses an id that is not this
 * workspace's, and refuses one the team has already acted on; both answers are shown as they
 * come back rather than being papered over. */
function withdrawPlanRequest(id) {
  if (!id) return;
  if (!confirm('Withdraw this plan request? Your plan stays exactly as it is, nothing was charged, and you can ask again any time.')) return;
  API.del('/v1/plan-requests/' + encodeURIComponent(id))
    .then(function () { toast('Request withdrawn', 'success'); loadMyPlanRequests(); })
    .catch(function (e) { toast('Could not withdraw: ' + e.message, 'error'); });
}

async function loadBillState() {
  const el = document.getElementById('billCard');
  if (!el) return;
  try {
    const b = await API.get('/billing/summary');
    const p = b && b.plan;
    const amount = Number((b && b.amount_due) || 0);
    const period = (b && b.amount_due_period) || 'month';
    const money = function (n) { return '$' + Number(n || 0).toFixed(2); };
    const when = function (iso) {
      try { return iso ? new Date(iso).toLocaleDateString() : ''; } catch (e) { return ''; }
    };
    const prev = b && b.previous_line;
    // THE SAME PLAN ENDED AND CARRIED ON (measured 2026-12-06 on the platform's own workspace):
    // re-seating a request for the plan a workspace ALREADY has closes the current ledger line and
    // opens a fresh one for the same plan, so `previous_line` arrives with move='canceled' while
    // `plan` is that very same plan and still active. The card then said "Your $149.00 Agency
    // subscription ended on 12/6/2026" directly above "Status active — current period ends
    // 12/6/2026": one screen telling a paying customer their plan ended and did not. A line that
    // closed and was immediately replaced by the SAME plan is a continuation; say so, because the
    // only thing the customer needs to know is that nothing lapsed and nothing was charged twice.
    const samePlanAsPrevious = !!(prev && p && prev.plan_slug === p.slug);
    let prevHtml = '';
    if (prev && amount > 0) {
      const line = money(prev.price_monthly) + ' ' + planLabel(prev.plan_slug);
      if (prev.move === 'upgrade') {
        prevHtml = '<p class="config-desc" data-bill-previous="upgrade"><strong>' + escapeHtml(line)
          + ' subscription ended the moment you upgraded'
          + (prev.ended_at ? ' (' + escapeHtml(when(prev.ended_at)) + ')' : '')
          + '.</strong> It is gone from the bill — you pay ' + escapeHtml(money(amount)) + ' a '
          + escapeHtml(period) + ', never both.</p>';
      } else if (prev.move === 'downgrade') {
        prevHtml = '<p class="config-desc" data-bill-previous="downgrade"><strong>You moved down from '
          + escapeHtml(line) + ' on ' + escapeHtml(when(prev.ended_at)) + '.</strong> You pay '
          + escapeHtml(money(amount)) + ' a ' + escapeHtml(period)
          + ', and your mailbox and every message stay exactly where they are.</p>';
      } else if (prev.move === 'canceled' && samePlanAsPrevious) {
        prevHtml = '<p class="config-desc" data-bill-previous="same-plan"><strong>Same plan, carried on.</strong> '
          + 'The ' + escapeHtml(line) + ' entry that ended on ' + escapeHtml(when(prev.ended_at))
          + ' was replaced by the same plan, so nothing lapsed and you are not paying twice.</p>';
      } else if (prev.move === 'canceled') {
        prevHtml = '<p class="config-desc" data-bill-previous="canceled">Your ' + escapeHtml(line)
          + ' subscription ended on ' + escapeHtml(when(prev.ended_at)) + '.</p>';
      }
    }
    if (!p || amount === 0) {
      el.innerHTML = card('Your bill',
        '<div class="stat-card accent" data-bill-amount="0"><div class="stat-value">$0.00</div>'
        + '<div class="stat-label">Free plan — nothing is billed</div></div>'
        + '<p class="config-desc" style="margin-top:10px">No subscription is charged to this account. '
        + 'One plan at a time, always.</p>' + prevHtml);
      return;
    }
    // WHAT THE APP MAY PROMISE ABOUT MONEY (2026-12-03). This card used to end with
    // "The next charge is on <date>" for every paid workspace - including the ones on this
    // platform, where NO card rail exists: GET /billing/plans answers card_checkout:false and
    // GET /billing/readiness can_sell:false with configured_processors:[]. Nothing can be
    // charged automatically, so that sentence promised a charge that could never happen. Ask the
    // plan list (the response the plan cards already use) and promise a charge ONLY when the rail
    // is really on; otherwise the date is a payment our team arranges by hand. When the read
    // fails the answer is UNKNOWN and the wording stays neutral - never a promise.
    let cardCheckout = null;
    try {
      const meta = await API.get('/billing/plans');
      cardCheckout = meta && meta.card_checkout === true;
    } catch (e) { cardCheckout = null; }
    const next = b.current_period_ends_at
      ? (periodEndInPast(b.current_period_ends_at)
          ? ' The period this plan was paid for ended on ' + periodEndDate(b.current_period_ends_at)
            + ', and no renewal has been recorded since \u2014 so nothing has been charged for the time after it.'
          : (cardCheckout === true
              ? ' The next charge is on ' + periodEndDate(b.current_period_ends_at) + '.'
              : ' Your next payment of ' + money(amount) + ' is due on ' + periodEndDate(b.current_period_ends_at)
                + '; card billing is not switched on yet, so our team arranges payment with you directly \u2014 '
                + 'nothing is charged automatically.'))
      : '';
    el.innerHTML = card('Your bill',
      '<div class="stats-grid">'
      + '<div class="stat-card accent" data-bill-amount="' + escapeHtml(String(amount)) + '">'
      + '<div class="stat-value">' + escapeHtml(money(amount))
      + '<span style="font-size:14px">/' + escapeHtml(period) + '</span></div>'
      + '<div class="stat-label">You pay — ' + escapeHtml(p.name || planLabel(p.slug)) + '</div></div>'
      + '<div class="stat-card" data-bill-lines="' + escapeHtml(String(b.open_lines || 0)) + '">'
      + '<div class="stat-value">' + escapeHtml(String(b.one_subscription === false ? (b.open_lines || 0) : 1)) + '</div>'
      + '<div class="stat-label">Subscription' + (b.one_subscription === false ? 's' : '') + '</div></div>'
      + '</div>'
      + '<p class="config-desc" style="margin-top:10px"><strong>One subscription.</strong> A workspace holds '
      + 'one plan at a time, so nothing is ever charged on top of this amount.' + escapeHtml(next) + '</p>'
      + prevHtml);
  } catch (e) {
    el.innerHTML = card('Your bill',
      '<p class="config-desc">' + escapeHtml(e.message || String(e)) + '</p>');
  }
}

// GET /api/billing/subscription and POST /api/billing/subscription/cancel exist and are live;
// neither had a caller, so a tenant had no way to see or cancel its plan.
// Fields shown are the ones the API actually returns (captured live 2026-09-22): id, tenant_id,
// plan_id, status, billing_cycle, current_period_*, canceled_at, trial_ends_at. There is no
// plan_name/plan_slug in this response, so no plan name is invented here.
//
// kanban t_8d91f70c — "Billing cycle" is DELIBERATELY not shown any more. The panel printed it
// while NO served surface could set it: both writers of tenant_plans.billing_cycle
// (POST/PATCH /api/billing/subscription) gate on the tenant's plan/billing record, which is an
// OPERATOR write (plan_id + feature_overrides are entitlement writes and there is no payment path
// in this app — checkout was retired 2026-09-25), and the tenants' own tokens answered 403.
// For every live row the stat could only ever print the free seat's literal default ('monthly'),
// i.e. it advertised a billing arrangement the workspace does not have. Cancel stays: cancelling
// to Free is a tenant-scoped action (is_tenant_billing_owner) and still works.
// kanban t_36824987 — a Free seat's OWN tenant_plans row is status='active' (all three live
// tenant_plans rows are free|active|monthly), so `status` alone CANNOT tell a paid subscription from
// the Free plan: the card used to offer an already-Free workspace a Cancel button whose confirm()
// read "This account drops to the Free plan immediately." — a paid subscription that does not exist.
// Which plan is Free is resolved HERE, from the plan list itself (`slug` is its only stable handle)
// and never from STATE.planId/planName: checkPlan() is async and runs beside this loader, and the
// shell re-renders on every keystroke, so a STATE read would make the card depend on a race. Compare
// the plan ID, never the name. A paid seat still gets the Cancel button and the real sentence.
async function loadSubscriptionState() {
  const el = document.getElementById('subscriptionCard');
  if (!el) return;
  try {
    const s = await API.get('/billing/subscription');
    const status = (s && s.status) || 'none';
    const ends = s && (s.current_period_ends_at || s.canceled_at);
    const planId = (s && s.plan_id) ? String(s.plan_id) : null;
    let freePlanId = null;
    try {
      const plans = famList(await API.get('/billing/plans'), 'plans');
      const free = (plans || []).find(function (p) {
        return String((p && p.slug) || '').toLowerCase() === 'free';
      });
      if (free && free.id) freePlanId = String(free.id);
    } catch (e) { /* no plan list, no determination: fall through to the status-only reading */ }
    const onFree = planId !== null && freePlanId !== null && planId === freePlanId;
    const active = !onFree && (status === 'active' || status === 'trialing');
    el.innerHTML = card('Subscription',
      '<div class="stats-grid">' +
        '<div class="stat-card accent"><div class="stat-value">' + escapeHtml(String(status)) + '</div><div class="stat-label">Status</div></div>' +
      '</div>' +
      '<p class="config-desc" style="margin-top:10px">' +
        (onFree
          ? 'You are on the Free plan \u2014 there is no paid subscription to cancel.'
          : active
            ? 'Cancelling drops this account to the Free plan immediately. '
              + (ends
                  ? (periodEndInPast(ends)
                      ? 'The period that was paid for ended on ' + periodEndDate(ends)
                        + ', and no renewal has been recorded since.'
                      : 'Current period ends ' + periodEndDate(ends) + '.')
                  : '')
            : 'No paid subscription is active.') +
      '</p>');
    const btn = document.getElementById('cancelSubBtn');
    if (btn) btn.style.display = active ? '' : 'none';
  } catch (e) {
    el.innerHTML = card('Subscription',
      '<p class="config-desc">' + escapeHtml(e.message || String(e)) + '</p>');
  }
}

async function cancelSubscription() {
  if (!confirmThen('Cancel your subscription? This account drops to the Free plan immediately.')) return;
  const btn = document.getElementById('cancelSubBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Cancelling…'; }
  try {
    await API.post('/billing/subscription/cancel', {});
    toast('Subscription cancelled — you are on the Free plan', 'success');
    await loadSubscriptionState();
    await loadCredits();
  } catch (e) {
    toast(e.message || 'Could not cancel the subscription', 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Cancel subscription'; }
  }
}

// ===== BILLING: CREDITS =====
// Credits endpoints (balance / usage) had no caller; the billing page only ever listed plans.
async function loadCredits() {
  const el = document.getElementById('creditsCard');
  if (!el) return;
  try {
    const b = await API.get('/billing/credits/balance');
    const u = await API.get('/billing/credits/usage?per_page=10');
    const allowance = b.allowance || 0, consumed = b.consumed || 0, remaining = b.remaining || 0;
    const pct = allowance > 0 ? Math.min(100, Math.round((consumed / allowance) * 100)) : 0;
    // A fake "0 of 0" is worse than no number (2026-12-01): the server now says whether the plan
    // actually meters credits (`metered`) and whether AI is on it (`ai_included`). An Agency
    // workspace was shown "0 remaining / 0 of 0 used" while its plan included AI and nothing
    // consumed a credit, so the card states the real situation instead of a zero.
    const metered = b.metered === true;
    const aiIncluded = b.ai_included === true;
    const meterHtml = metered
      ? ('<div class="stat-card accent"><div class="stat-value">' + remaining + '</div><div class="stat-label">Remaining</div></div>' +
         '<div class="stat-card"><div class="stat-value">' + consumed + ' / ' + allowance + '</div><div class="stat-label">Used this period (' + pct + '%)</div></div>')
      : (aiIncluded
        ? '<div class="stat-card accent"><div class="stat-value">Included</div><div class="stat-label">AI is on your plan — no credit cap</div></div>'
        : '<div class="stat-card"><div class="stat-value">Not included</div><div class="stat-label">AI is not on your plan</div></div>');
    const meterDesc = metered
      ? 'Credits are consumed by the features above. There is no self-serve purchase route: the old \u201cbuy credits\u201d route granted credits with no payment attached and was removed, and the unfinished checkout route it pointed at was retired rather than shipped (2026-09-25).'
      : 'This plan does not meter credits, so there is no balance to run down.';
    const txns = (u && u.transactions) || [];
    let rows;
    if (txns.length) {
      rows = '<table style="width:100%;border-collapse:collapse;font-size:.82rem"><thead><tr>' +
        '<th style="text-align:left;padding:6px">Action</th><th style="text-align:right;padding:6px">Credits</th>' +
        '<th style="text-align:left;padding:6px">Description</th><th style="text-align:left;padding:6px">Date</th>' +
        '</tr></thead><tbody>' +
        txns.map(function (t) {
          // The API serialises each row as a 5-tuple: [id, action_type, credits, description, created_at]
          const action = Array.isArray(t) ? t[1] : (t.action_type || '');
          const credits = Array.isArray(t) ? t[2] : (t.credits || 0);
          const desc = Array.isArray(t) ? t[3] : (t.description || '');
          const when = Array.isArray(t) ? t[4] : t.created_at;
          const col = credits < 0 ? 'var(--error,#e5484d)' : 'var(--success,#3fb950)';
          return '<tr><td style="padding:6px;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(String(action)) + '</td>' +
            '<td style="padding:6px;text-align:right;border-top:1px solid var(--border,#2a2a2a);color:' + col + '">' + credits + '</td>' +
            '<td style="padding:6px;border-top:1px solid var(--border,#2a2a2a)">' + escapeHtml(String(desc || '')) + '</td>' +
            '<td style="padding:6px;border-top:1px solid var(--border,#2a2a2a)">' + (when ? new Date(when).toLocaleString() : '—') + '</td></tr>';
        }).join('') + '</tbody></table>';
    } else {
      rows = '<div class="empty-state" style="padding:12px"><p>No credit transactions yet.</p></div>';
    }
    el.innerHTML = card('Credits',
      '<div class="stats-grid">' + meterHtml + '</div>' + rows +
      '<p class="config-desc" style="margin-top:10px">' + meterDesc + '</p>');
  } catch (e) {
    el.innerHTML = card('Credits', '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed('your credit balance')) + '</p>');
  }
}

// ONE feature shape for every plan card in this shell. GET /api/billing/plans returns each plan's
// `features` as a JSONB OBJECT ({"max_contacts":100,"api_access":true, …}) — NOT a list — so
// (p.features || []).slice(0, 6) threw "slice is not a function" and no plan card could paint.
// Show what the plan really enables (true) or sizes (a positive number); a plain array is still
// honoured for a plan that stores a list.
// A plan card is read by a BUYER, so the JSONB object in `plans.features` is translated into plain
// English ONCE, here, for both shells (the tenant's Compare Plans card and the admin Billing tab).
// It used to print the machine key itself — "max users (1)", "api calls per day (100)",
// "account health monitoring" — with a ✓ in front of a LIMIT, which reads as a benefit. A ceiling
// now reads as a ceiling ("Up to 100 contacts"), a module reads in the words the console itself
// uses ("Support tickets"), and the numbers a buyer compares first come first.
const PLAN_NUM = (n) => Number(n).toLocaleString('en-US');
const PLAN_FEATURE_COPY = {
  max_contacts: (n) => 'Up to ' + PLAN_NUM(n) + ' contacts',
  max_users: (n) => (n === 1 ? '1 user' : 'Up to ' + PLAN_NUM(n) + ' users'),
  campaigns: () => 'Email campaigns',
  catch_all: () => 'Catch-all mailboxes',
  email_templates: () => 'Email templates',
  support_tickets: () => 'Support tickets',
  ai_enabled: () => 'AI assistant',
  automation_enabled: () => 'Automation rules',
  private_email: () => 'Your own private email domain',
  agency_workspace: () => 'Agency workspace',
  pipelines: (n) => (n === 1 ? '1 pipeline' : 'Up to ' + PLAN_NUM(n) + ' pipelines'),
  integrations: (n) => (n === 1 ? '1 integration' : 'Up to ' + PLAN_NUM(n) + ' integrations'),
  email_domains: (n) => (n === 1 ? '1 email domain' : 'Up to ' + PLAN_NUM(n) + ' email domains'),
  email_mailboxes: (n) => (n === 1 ? '1 mailbox' : 'Up to ' + PLAN_NUM(n) + ' mailboxes'),
  email_storage_mb: (n) => (n >= 1024 ? PLAN_NUM(n / 1024) + ' GB' : PLAN_NUM(n) + ' MB') + ' of mail storage',
  max_widgets: (n) => (n === 1 ? '1 website widget' : 'Up to ' + PLAN_NUM(n) + ' website widgets'),
  storage_gb: (n) => (n < 1 ? Math.round(n * 1000) + ' MB' : PLAN_NUM(n) + ' GB') + ' of file storage',
  api_calls_per_day: (n) => PLAN_NUM(n) + ' API calls a day',
  email_history_days: (n) => 'Up to ' + PLAN_NUM(n) + ' days of email history',
  onboarding_checklists: () => 'Onboarding checklists',
  account_health_monitoring: () => 'Account health monitoring',
};
// Three numbers, then the modules that actually differ between plans, then the remaining ceilings:
// six lines have to carry the whole comparison, so the top of the card is the part a buyer decides on.
const PLAN_FEATURE_ORDER = ['max_contacts', 'max_users', 'pipelines', 'ai_enabled', 'automation_enabled',
  'campaigns', 'catch_all', 'email_templates', 'support_tickets', 'private_email', 'agency_workspace',
  'integrations', 'email_domains', 'email_mailboxes', 'email_storage_mb', 'max_widgets', 'storage_gb',
  'api_calls_per_day', 'email_history_days', 'onboarding_checklists', 'account_health_monitoring'];

function planFeatureKeyLabel(k) {
  const s = String(k).replace(/_/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function planFeatureList(raw) {
  if (Array.isArray(raw)) {
    return raw.slice(0, 6).map(f => (typeof f === 'string' ? f : (f && (f.name || f.key)) || '')).filter(Boolean);
  }
  if (!raw || typeof raw !== 'object') return [];
  // false / 0 / null means the plan does NOT include it: printing a ✓ there is a promise the app
  // does not keep, so those keys stay off the card entirely.
  const say = (k) => {
    const v = raw[k];
    if (v === true) return PLAN_FEATURE_COPY[k] ? PLAN_FEATURE_COPY[k]() : planFeatureKeyLabel(k);
    if (typeof v === 'number' && v > 0) {
      return PLAN_FEATURE_COPY[k] ? PLAN_FEATURE_COPY[k](v) : planFeatureKeyLabel(k) + ' (' + PLAN_NUM(v) + ')';
    }
    return null;
  };
  const known = PLAN_FEATURE_ORDER.filter(k => Object.prototype.hasOwnProperty.call(raw, k)).map(say).filter(Boolean);
  const rest = Object.keys(raw)
    .filter(k => PLAN_FEATURE_ORDER.indexOf(k) === -1)
    .map(say).filter(Boolean);
  return known.concat(rest).slice(0, 6);
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['billing'] = () => {
    // NOTE: payment history is still absent on purpose — GET /api/billing/checkout/sessions read
    // a table that does not exist and was deleted. The CANCEL action, by contrast, works now:
    // its role gate used to require 'client_admin', which no registration path assigns, so every
    // real tenant got 403. Fixed + proved live 2026-09-22 (owner -> 200, plan drops to Free).
    return pageHeader('Billing & Plans', 'Manage subscription plans and pricing',
      '<button class="btn btn-ghost btn-sm" id="cancelSubBtn" onclick="cancelSubscription()">Cancel subscription</button>') +
    '<div id="billCard"><div class="loading-wrap"><div class="spinner"></div> Loading your bill...</div></div>' +
    // The customer's OWN plan asks, read back from GET /api/v1/plan-requests (2026-11-30).
    '<div id="myPlanRequests"></div>' +
    '<div id="subscriptionCard"><div class="loading-wrap"><div class="spinner"></div> Loading subscription...</div></div>' +
    '<div id="creditsCard"><div class="loading-wrap"><div class="spinner"></div> Loading credits...</div></div>' +
    '<div id="plansContent"><div class="loading-wrap"><div class="spinner"></div> Loading plans...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['features-plans'] = () => {
    let html = pageHeader('Features & Plans', 'Turn modules on or off per plan — enforced on every request') +
      '<div id="fpWrap"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading feature registry...</div></div>' +
      '<br>' +
      // ONE WORKSPACE (David, 2026-11-30): the same gate, overridden for a single customer without
      // touching the plan. Writes `tenant_plans.feature_overrides` — resolution step 1, which wins
      // over the plan — so the button and the door cannot disagree.
      card('One workspace — grant or refuse a feature',
        '<p class="form-hint" style="margin-top:0">Use this when one company needs a capability their plan does not sell, or must lose one their plan does. It writes the per-workspace override the app checks before the plan, and it changes no other workspace.</p>' +
        '<div class="form-group"><label for="entTenant">Workspace</label><select id="entTenant" data-ops="entitlement-tenant" onchange="loadEntitlements()"></select></div>' +
        '<div id="entList" data-ops="entitlement-list" class="form-hint">Pick a workspace to see what it is entitled to.</div>') +
      '<br>' +
      card('Per-plan feature map (reference)',
        '<p class="form-hint" style="margin-top:0">Every registered key as the resolver answers it for this workspace, with the source of the answer (override beats plan; no plan grants everything).</p>' +
        '<div id="entResolved" class="form-hint"></div>') +
      '<br>' +
      // CARD 19 — HOW MANY BOOKING CALENDARS EACH PLAN MAY CREATE (David, 2026-12-29). The number the
      // calendar-create door reads; leave a box empty for no ceiling. A change takes effect on the
      // very next create attempt — no deploy.
      card('How many booking calendars each plan may create',
        '<p class="form-hint" style="margin-top:0">Leave a box empty for no limit. 0 means that plan sells no booking calendars. A workspace on the plan can create this many calendars, and the next attempt after a change follows the new number straight away.</p>' +
        '<div id="planCalWrap" data-ops="plan-calendar-limits" class="form-hint">Loading…</div>');
    // A RENDERER RUNS BEFORE ITS HTML IS INSERTED (`renderTab` assigns `container.innerHTML = fn()`,
    // so `#fpWrap` does not exist while this function is still returning). Calling the loader directly
    // here found no element, returned early, and the panel said "Loading feature registry..." for ever
    // on the FIRST visit to the screen (measured 2026-11-18; a second visit only worked because the
    // previous render's node was still in the DOM). Defer one tick so the node exists.
    setTimeout(loadFeatureMatrix, 0);
    setTimeout(loadEntTenantOptions, 0);
    setTimeout(loadPlanCalendarLimits, 0);
    return html;
  };

// One press on a tier in the plan list files the SAME ask the comparison modal files
// (`POST /api/v1/plan-requests`, scoped to the caller's workspace by the server). The sentence under
// the card branches on what the server actually did: the row is always in the queue, but the operator
// alert is withheld for a test identity, for the operator's own workspace, and while sending is
// paused — so the copy never promises an email that did not go out (same rule as the modal).
/** `$30.53` from cents. Display only — every amount this screen shows comes from the server. */
function centsMoney(cents) {
  const n = Number(cents);
  if (!isFinite(n)) return '$0.00';
  return '$' + (n / 100).toFixed(2);
}

/** Pay for a plan on the rail pressed (card or PayPal). The server prices it; nothing is computed here. */
async function billingPayRail(btn) {
  if (!btn || btn.disabled) return;
  const slug = btn.getAttribute('data-plan-slug') || '';
  const rail = btn.getAttribute('data-billing-pay-rail') === 'paypal' ? 'paypal' : 'card';
  const interval = String(btn.getAttribute('data-pay-interval') || 'month') === 'year' ? 'yearly' : 'monthly';
  const noteEl = (btn.closest('[data-billing-plan]') || document).querySelector('[data-billing-plan-note]');
  const original = btn.textContent;
  const say = (msg) => {
    if (noteEl) { noteEl.style.display = 'block'; noteEl.textContent = msg; }
    btn.disabled = false;
    btn.textContent = original;
  };
  btn.disabled = true;
  btn.textContent = 'Opening secure checkout…';
  try {
    const d = await API.call('POST', '/billing/checkout/session',
      { plan_slug: slug, interval: interval, rail: rail });
    const url = d && typeof d.url === 'string' ? d.url.trim() : '';
    if (!url) {
      say('The checkout did not return a payment page, so nothing was charged. Press “Request this plan” and our team will take it from here.');
      return;
    }
    try { window.location.href = url; } catch (_) {
      say('Could not open the secure checkout page. Press “Request this plan” and our team will take it from here.');
    }
  } catch (e) {
    say(e && e.message ? e.message : 'The secure checkout could not be started, so nothing was charged.');
  }
}

async function billingRequestPlan(btn) {
  if (!btn || btn.disabled) return;
  const slug = btn.getAttribute('data-billing-request-plan') || '';
  const name = btn.getAttribute('data-plan-name') || slug || 'this plan';
  const user = STATE.user || {};
  if (!user.account_id) { toast('Please sign in again to send a plan request', 'error'); return; }
  const noteEl = () => (btn.parentNode && btn.parentNode.querySelector('[data-billing-plan-note]')) || null;
  btn.disabled = true;
  btn.textContent = 'Sending…';
  try {
    const onInbox = String(STATE.planName || '').toLowerCase() === 'inbox';
    // WHICH PRICE: this screen used to advertise "or $290/yr — two months free" under a single
    // button that asked monthly, so the annual ask was unrecordable here. The yearly button names
    // the interval and the server stores it for the operator's seat step (migration 262).
    const wantYearly = String(btn.getAttribute('data-pay-interval') || '') === 'year';
    const d = await API.call('POST', '/v1/plan-requests', {
      plan_slug: slug,
      billing_cycle: wantYearly ? 'yearly' : 'monthly',
      note: 'Asked from the Plans & Billing plan list while on ' + (STATE.planName || 'no plan') + ' today.'
        + (onInbox
          ? ' IMPORTANT: this upgrade must cancel the $1 Inbox subscription in the same step — the '
            + 'workspace must never be billed $1 on top of the new plan.'
          : '')
        + ' Workspace: ' + (user.account_name || user.company || '(unnamed)') + '.'
    });
    btn.textContent = '✓ Request sent';
    const already_filed = String((d && d.status) || '') === 'existing';
    const notified = d && d.notified === true;
    const el = noteEl();
    if (el) {
      el.style.display = 'block';
      el.textContent = already_filed
        ? 'Already with our team — this account’s request for the ' + name
          + ' plan was filed earlier and is in CoreSwift’s queue. Nothing was charged.'
        : notified
        ? 'Request sent — CoreSwift has been notified and will review this account for the ' + name
          + ' plan and email you. Nothing was charged.'
        : 'Request sent — it is in CoreSwift’s queue for the ' + name
          + ' plan, and the team reads it there. No notification email went out for this request. '
          + 'Nothing was charged.';
    }
  } catch (e) {
    btn.disabled = false;
    btn.textContent = 'Request this plan';
    toast('The request could not be sent: ' + e.message, 'error');
  }
}

/* tab registry entry moved out of the base literal */
TAB_LOADERS['billing'] = async () => {
    const plansContentEl = document.getElementById('plansContent');
    if (!plansContentEl) return;
    await loadCredits();
    await loadBillState();
    await loadMyPlanRequests();
    await loadSubscriptionState();
    try {
      // GET /api/billing/plans answers an ENVELOPE ({page,per_page,plans,total}) with the 6 real plans
      // under `plans`; the reader tested Array.isArray() on that envelope, so this tab painted "No
      // plans defined" for every caller. Behind it sat a SECOND defect the envelope hid: a plan's
      // `features` is a JSONB OBJECT, so (p.features || []).slice(0, 6) threw "slice is not a
      // function" and not one card could paint. Both are fixed here, in the console's Billing tab shape.
      const plansRes = await API.get('/billing/plans');
      const plans = famList(plansRes, 'plans');
      // Whether a card rail exists at all. When it does not (this install's state today), the money
      // is arranged by a person, so the tier a workspace is ALREADY on must offer that ask too.
      const cardCheckout = !!(plansRes && plansRes.card_checkout === true);
      // TWO RAILS (David, 2026-12-11). Each rail is offered only when it can take money: the server
      // answers `rails.card.available` / `rails.paypal.available`, and the two prices come back in
      // cents so this page never does money arithmetic of its own.
      const rails = (plansRes && plansRes.rails) || {};
      const cardRail = !!(rails.card && rails.card.available) || cardCheckout;
      const paypalRail = !!(rails.paypal && rails.paypal.available);
      const discountCopy = (plansRes && plansRes.discount_copy) || '5% off when you pay by card';
      // THE PLAN LIST IS A BUY SCREEN, NOT A REFERENCE CHART (2026-12-03). It printed five tier cards
      // with their feature bullets and NO action at all: the only door was the "Upgrade Now" banner,
      // while the guide told every customer that "each tier that is not yours carries Request this
      // plan" and that a tier with an annual price shows it under the monthly one. Measured live as a
      // Free workspace: the whole Billing screen exposed three buttons (Upgrade Now, Dismiss, Cancel),
      // no tier carried an ask, and no card showed the yearly price the catalogue sells. Each card now
      // says which tier is CURRENT, shows its annual price, and a non-current tier files the same
      // `POST /api/v1/plan-requests` the comparison modal files — one press, no modal.
      // THE TIER YOU ARE ON NEEDS A DOOR TOO (2026-12-06). Every NON-current card files an ask, but
      // the tier the workspace is already on rendered no action at all — so a customer whose paid
      // period had ended, on an install with no card rail, had no way to say "keep me on this plan";
      // the only route was the contact form. One subscription read now answers both facts: which plan
      // is current, and when its paid period ends. A failed read paints no renew ask (nothing claimed).
      const subState = await API.get('/billing/subscription').catch(() => null);
      let currentId = STATE.planId ? String(STATE.planId) : '';
      if (!currentId && subState && subState.plan_id) currentId = String(subState.plan_id);
      const periodEnd = subState && subState.current_period_ends_at;
      // A person arranges the money whenever no card rail exists, and always once the paid period
      // has run out with no renewal recorded - the customer must be able to ask for either.
      const renewNeeded = !cardCheckout || periodEndInPast(periodEnd);
      // Tiers this workspace has ALREADY asked for, so a repeat press says "already with our team"
      // instead of filing a second identical ask. Same read the modal's "Your plan requests" box uses.
      const asked = {};
      try {
        const rq = await API.get('/v1/plan-requests');
        ((rq && rq.items) || []).forEach(it => {
          if (it && it.plan_slug && String(it.state || '') !== 'closed') asked[String(it.plan_slug)] = String(it.state || 'open');
        });
      } catch (e) { /* the grid still renders */ }
      let html = '';
      if (plans.length > 0) {
        html = '<div class="plans-grid">';
        plans.forEach(p => {
          const price = p.price_monthly || p.price || 0;
          const yearly = Math.round(Number(p.price_yearly) || 0);
          const features = planFeatureList(p.features);
          const slug = String(p.slug || '');
          const isCurrent = !!(currentId && String(p.id) === currentId);
          const already = asked[slug];
          // A $0 TIER IS NOT A PURCHASE (2026-12-03). Every non-current card carried "Request this
          // plan", so a paid workspace's Free card offered an action the server refuses — a buy
          // screen with a button that cannot work, answering the customer with a developer sentence.
          // Free is included with every account (Cancel subscription returns a paid workspace to it),
          // so a $0 card says that instead of asking.
          const priced = price > 0 || yearly > 0;
          // The two numbers, straight from the server (cents). Fall back to the bare price only when
          // an older API answer carried no pricing block — never to arithmetic done here.
          const pr = (p.pricing && typeof p.pricing === 'object') ? p.pricing : {};
          const mPr = pr.monthly || null;
          const yPr = pr.yearly || null;
          const monthCard = mPr ? Number(mPr.card_cents) || 0 : Math.round(price * 100);
          const monthList = mPr ? Number(mPr.list_cents) || monthCard : monthCard;
          const yearCard = yPr ? Number(yPr.card_cents) || 0 : (yearly > 0 ? yearly * 100 : 0);
          const yearList = yPr ? Number(yPr.list_cents) || yearCard : yearCard;
          // The two ways to pay, side by side — a rail with no working payment path is NOT offered.
          const railButtons = priced ? (
            (cardRail
              ? `<button class="btn btn-primary btn-sm" data-billing-pay-rail="card" data-plan-slug="${escapeHtml(slug)}" data-pay-interval="month">Credit card — ${centsMoney(monthCard)}/mo</button>`
              : '')
            + (paypalRail
              ? ` <button class="btn btn-secondary btn-sm" data-billing-pay-rail="paypal" data-plan-slug="${escapeHtml(slug)}" data-pay-interval="month">PayPal — ${centsMoney(monthList)}/mo</button>`
              : '')
            + (yearCard > 0 && (cardRail || paypalRail)
              ? `<div style="margin-top:8px">`
                + (cardRail ? `<button class="btn btn-ghost btn-sm" data-billing-pay-rail="card" data-plan-slug="${escapeHtml(slug)}" data-pay-interval="year">Credit card — ${centsMoney(yearCard)}/yr</button>` : '')
                + (paypalRail ? ` <button class="btn btn-ghost btn-sm" data-billing-pay-rail="paypal" data-plan-slug="${escapeHtml(slug)}" data-pay-interval="year">PayPal — ${centsMoney(yearList)}/yr</button>` : '')
                + `</div>`
              : '')
          ) : '';
          const requestButton = `<button class="btn btn-${railButtons ? 'ghost' : 'primary'} btn-sm" data-billing-request-plan="${escapeHtml(slug)}" data-plan-name="${escapeHtml(String(p.name || ''))}" style="margin-top:10px">Request this plan</button>`;
          html += `<div class="plan-card${isCurrent ? ' current' : ''}" data-billing-plan="${escapeHtml(slug)}">
            ${isCurrent ? '<span class="badge badge-primary plan-badge">Current</span>' : ''}
            <div class="plan-name">${escapeHtml(p.name)}</div>
            <div class="plan-price">${centsMoney(monthCard)}<span>/mo by card</span>${priced ? `<div class="form-hint" data-plan-rail-prices="1" style="margin-top:4px;font-size:12px">list ${centsMoney(monthList)} — ${escapeHtml(discountCopy)} · ${centsMoney(monthList)}/mo with PayPal</div>` : ''}${yearly > 0 ? `<div style="font-size:12px;opacity:.75;margin-top:2px">or ${centsMoney(yearCard)}/yr by card — list ${centsMoney(yearList)}</div>` : ''}</div>
            <ul class="plan-features">
              ${features.map(f => `<li class="check">✓ ${escapeHtml(f)}</li>`).join('')}
            </ul>
            ${isCurrent
              ? (priced && renewNeeded
                ? (already
                  ? `<div class="form-hint" data-plan-asked="1" style="margin-top:10px">Asked — ${already === 'contacted' ? 'our team has been in touch' : 'it is with our team'}.</div>`
                  : `<button class="btn btn-primary btn-sm" data-billing-request-plan="${escapeHtml(slug)}" data-plan-name="${escapeHtml(String(p.name || ''))}" data-renew-current="1" style="margin-top:10px">Ask our team to arrange payment</button>`
                    + `<div class="form-hint" data-renew-note="1" style="margin-top:8px">You are on this plan. ${periodEndInPast(periodEnd) ? 'Its paid period has ended and no renewal is recorded, so nothing has been charged since.' : 'Card billing is not switched on, so our team arranges payment with you directly.'} Press the button and they will set it up — nothing is charged from here.</div>`)
                : '')
              : (already
                ? `<div class="form-hint" data-plan-asked="1" style="margin-top:10px">Asked — ${already === 'contacted' ? 'our team has been in touch' : 'it is with our team'}.</div>`
                : (!priced
                  ? `<div class="form-hint" data-plan-free="1" style="margin-top:10px">Included with every account — <strong>Cancel subscription</strong> returns a paid workspace here.</div>`
                  : `<div data-billing-buy="1">${railButtons}</div>` + requestButton
                    + (yearly > 0 && !railButtons
                      ? ` <button class="btn btn-ghost btn-sm" data-billing-request-plan="${escapeHtml(slug)}" data-plan-name="${escapeHtml(String(p.name || ''))}" data-pay-interval="year" style="margin-top:10px">Request yearly — $${yearly}/yr</button>`
                      : '')))}
            <div data-billing-plan-note="1" style="display:none;font-size:12px;color:var(--text-secondary);margin-top:6px"></div>
          </div>`;
        });
        html += '</div>';
      } else {
        html = '<div class="card"><div class="card-body"><div class="empty-state"><div class="empty-icon">💳</div><h3>No plans defined</h3><p>Create subscription plans for your platform.</p></div></div></div>';
      }
      plansContentEl.innerHTML = html;
      // Wired after the markup exists: the pane is rebuilt on every visit, so a listener bound at
      // first paint would go stale (the same rule the comparison modal follows).
      plansContentEl.querySelectorAll('[data-billing-request-plan]').forEach(b => {
        b.addEventListener('click', () => billingRequestPlan(b));
      });
      plansContentEl.querySelectorAll('[data-billing-pay-rail]').forEach(b => {
        b.addEventListener('click', () => billingPayRail(b));
      });
    } catch(e) {
      plansContentEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('the plans'))}</p></div></div>`;
    }
  };

/* HOW TO PAY ON THE BILLING SCREEN (2026-12-04).
   The operator's own words ("How customers pay") reach a buyer in the UPGRADE modal, which is
   where a plan is picked. The console's confirmation sentence and the admin guide both say the
   same words appear on the customer's plan ladder, and the Billing screen itself said nothing:
   a customer sitting on their bill had to open the upgrade modal to learn where the money goes.
   This wrapper renders the same payload (GET /api/v1/public/plans -> payment_instructions) as a
   card above the plan list after the tab's own loader has run. Empty or absent leaves the screen
   exactly as it was, and the card is inserted once per render (guarded inside the tab pane only,
   so the modal's own copy of the block cannot suppress it). */
(function () {
  'use strict';
  if (typeof TAB_LOADERS === 'undefined' || !TAB_LOADERS || typeof TAB_LOADERS.billing !== 'function') return;
  if (TAB_LOADERS.billing.__howToPayWrapped) return;
  var original = TAB_LOADERS.billing;
  var wrapped = async function () {
    await original.apply(this, arguments);
    try {
      var pane = document.getElementById('tabPanels') || document;
      if (pane.querySelector('[data-how-to-pay]')) return;
      var target = document.getElementById('plansContent');
      if (!target || !target.parentNode) return;
      var res = await fetch('/api/v1/public/plans', { headers: { 'Accept': 'application/json' } });
      if (!res.ok) return;
      var d = await res.json();
      var words = d && typeof d.payment_instructions === 'string' ? d.payment_instructions.trim() : '';
      if (!words) return;
      var box = document.createElement('div');
      box.setAttribute('data-how-to-pay', '1');
      box.style.cssText = 'margin:0 0 20px;padding:14px 16px;border:1px solid rgba(128,128,128,.35);border-left:4px solid #2563eb;border-radius:8px';
      var title = document.createElement('div');
      title.style.cssText = 'font-weight:700;margin-bottom:6px';
      title.textContent = 'How to pay for a paid plan';
      var para = document.createElement('p');
      para.style.cssText = 'margin:0;font-size:13px;white-space:pre-wrap;color:var(--text-secondary)';
      para.textContent = words;
      box.appendChild(title);
      box.appendChild(para);
      target.parentNode.insertBefore(box, target);
    } catch (e) { /* the price list is a courtesy here; never break the billing screen for it */ }
  };
  wrapped.__howToPayWrapped = true;
  TAB_LOADERS.billing = wrapped;
})();
