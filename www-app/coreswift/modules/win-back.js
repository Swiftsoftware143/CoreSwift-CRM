/* CoreSwift console module: win-back (kanban t_8b82d1c2, Card 9)
 * WIN-BACK BUILDER AND REPORT — four steps that create a NORMAL automation in DRAFT:
 *   (1) who: past customers or old leads
 *   (2) quiet for: 30 / 60 / 90 days or a custom number
 *   (3) offer: none or an IncentiveSwift campaign
 *   (4) messages: choose a win-back template, then edit its subject / wait / body
 * The preview count is shown BEFORE saving and uses the SAME server statement the scan uses
 * (quiet = no reply, click, booking, call or purchase — email opens do not count; do-not-contact
 * people and anyone with an open deal, open ticket or upcoming booking are left out; a person
 * enters the same win-back at most once every 180 days). Nothing sends until the draft is turned on.
 * The report shows people entered, replied, booked, bought and revenue (from the same money the
 * revenue report counts).
 */

/* Inline guide content lives in modules/guide.js -> window.appGuidePages['win-back']. */

const WIN_BACK_STATE = { options: null, rules: [], selectedId: null, preview: null, steps: [], previewSeq: 0 };

TAB_RENDERERS['win-back'] = function winBackRenderer() {
  return pageHeader('Win-back',
      'Bring back past customers or old leads who have gone quiet — saved as a draft automation; nothing sends until you turn it on',
      '<button class="btn btn-secondary btn-sm" onclick="loadWinBack()">Refresh</button>') +
    '<div class="config-desc" id="winBackGuideLine" style="margin:-4px 0 12px">' +
      'Who: past customers or old leads · Quiet: no reply, click, booking, call or purchase in the ' +
      'chosen period (email opens do not count) · Left out: do-not-contact people, and anyone with an ' +
      'open deal, open ticket or upcoming booking · A person enters the same win-back at most once ' +
      'every 180 days · It saves a NORMAL automation as a DRAFT: nothing sends until you turn it on.' +
    '</div>' +
    '<div id="winBackBody"><div class="loading-wrap"><div class="spinner"></div> Reading your win-back options...</div></div>';
};

TAB_LOADERS['win-back'] = function () { loadWinBack(); };

async function loadWinBack() {
  const el = document.getElementById('winBackBody');
  if (!el) return;
  let options, rules;
  try {
    [options, rules] = await Promise.all([API.get('/win-back/options'), API.get('/win-back/rules')]);
  } catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error)">' +
      'Could not load the win-back builder just now: ' + escapeHtml(e.message || String(e)) + '</p></div></div>';
    return;
  }
  WIN_BACK_STATE.options = options || { templates: [], offers: {} };
  WIN_BACK_STATE.rules = (rules && rules.rules) || [];
  if (!WIN_BACK_STATE.selectedId) WIN_BACK_STATE.selectedId = WIN_BACK_STATE.selectedId || null;
  if (WIN_BACK_STATE.rules.length && !WIN_BACK_STATE.selectedId) {
    WIN_BACK_STATE.selectedId = WIN_BACK_STATE.rules[0].id;
  }
  renderWinBack();
  updateWinBackPreview();
  if (WIN_BACK_STATE.selectedId) loadWinBackReport(WIN_BACK_STATE.selectedId);
}

function winBackTemplates() {
  return (WIN_BACK_STATE.options && WIN_BACK_STATE.options.templates) || [];
}

function winBackOffers() {
  return (WIN_BACK_STATE.options && WIN_BACK_STATE.options.offers) || { connected: false, campaigns: [] };
}

function winBackSelectedTemplate() {
  const sel = document.getElementById('wbTemplate');
  const id = sel ? sel.value : '';
  return winBackTemplates().find(function (t) { return t.id === id; }) || null;
}

function winBackStepRowsHtml() {
  const steps = WIN_BACK_STATE.steps || [];
  if (!steps.length) {
    return '<div class="config-desc">Pick a template above to load its messages, then edit them here. ' +
      'You can also write your own message below.</div>';
  }
  return steps.map(function (st, i) {
    return '<div class="card" style="margin-bottom:10px"><div class="card-body">' +
      '<div style="font-weight:600;margin-bottom:6px">Message ' + (i + 1) + '</div>' +
      '<div class="form-group"><label>Subject</label><input type="text" id="wbStepSubject' + i +
        '" value="' + escapeHtmlAttr(st.subject || '') + '" maxlength="300"></div>' +
      '<div class="form-group"><label>Send this many days after the win-back starts</label>' +
        '<input type="number" id="wbStepDays' + i + '" min="0" max="365" value="' +
        escapeHtmlAttr(String(st.delay_days || 0)) + '" style="max-width:140px"></div>' +
      '<div class="form-group"><label>Message</label><textarea id="wbStepBody' + i +
        '" rows="5">' + escapeHtml(st.body || '') + '</textarea></div>' +
      '<button type="button" class="btn btn-ghost btn-sm" onclick="winBackRemoveStep(' + i + ')">Remove this message</button>' +
      '</div></div>';
  }).join('');
}

function winBackPickTemplate() {
  const tpl = winBackSelectedTemplate();
  WIN_BACK_STATE.steps = tpl && Array.isArray(tpl.steps)
    ? tpl.steps.map(function (s) { return { subject: s.subject || '', body: s.body || '', delay_days: s.delay_days || 0 }; })
    : [];
  const holder = document.getElementById('wbSteps');
  if (holder) holder.innerHTML = winBackStepRowsHtml();
}

function winBackAddStep() {
  winBackCollectSteps();
  if (WIN_BACK_STATE.steps.length >= 10) { toast('A win-back can carry at most 10 messages.', 'error'); return; }
  WIN_BACK_STATE.steps.push({ subject: '', body: '', delay_days: 7 });
  const holder = document.getElementById('wbSteps');
  if (holder) holder.innerHTML = winBackStepRowsHtml();
}

function winBackRemoveStep(i) {
  winBackCollectSteps();
  WIN_BACK_STATE.steps.splice(i, 1);
  const holder = document.getElementById('wbSteps');
  if (holder) holder.innerHTML = winBackStepRowsHtml();
}

function winBackCollectSteps() {
  const steps = WIN_BACK_STATE.steps || [];
  return steps.map(function (st, i) {
    const subj = document.getElementById('wbStepSubject' + i);
    const days = document.getElementById('wbStepDays' + i);
    const body = document.getElementById('wbStepBody' + i);
    return {
      subject: subj ? subj.value : (st.subject || ''),
      delay_days: days ? (parseInt(days.value, 10) || 0) : (st.delay_days || 0),
      body: body ? body.value : (st.body || '')
    };
  });
}

function winBackDaysValue() {
  const sel = document.getElementById('wbDays');
  const mode = sel ? sel.value : '30';
  if (mode !== 'custom') return parseInt(mode, 10) || 30;
  const inp = document.getElementById('wbDaysCustom');
  return inp ? (parseInt(inp.value, 10) || 0) : 0;
}

function winBackOnDaysChange() {
  const sel = document.getElementById('wbDays');
  const custom = document.getElementById('wbDaysCustom');
  if (custom) custom.style.display = (sel && sel.value === 'custom') ? '' : 'none';
  updateWinBackPreview();
}

function winBackAudienceValue() {
  const sel = document.getElementById('wbAudience');
  return sel ? sel.value : 'past_customers';
}

async function updateWinBackPreview() {
  const box = document.getElementById('wbPreview');
  if (!box) return;
  const audience = winBackAudienceValue();
  const days = winBackDaysValue();
  if (!days || days < 1 || days > 3650) {
    box.innerHTML = '<div class="config-desc">Choose how long a person must be quiet (1 to 3650 days) to see how many people match.</div>';
    return;
  }
  const seq = ++WIN_BACK_STATE.previewSeq;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Counting matching people...</div>';
  let d;
  try {
    d = await API.get('/win-back/preview?audience=' + encodeURIComponent(audience) + '&days=' + encodeURIComponent(String(days)));
  } catch (e) {
    box.innerHTML = '<p style="color:var(--error)">Could not count matching people: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (seq !== WIN_BACK_STATE.previewSeq) return; /* a newer request is in flight */
  WIN_BACK_STATE.preview = d;
  const people = Array.isArray(d.people) ? d.people : [];
  const rows = people.map(function (p) {
    return ['<strong>' + escapeHtml(p.name || '—') + '</strong>' + (p.email ? '<div class="config-desc">' + escapeHtml(p.email) + '</div>' : ''),
      escapeHtml(String(p.days_quiet || 0)) + ' days quiet'];
  });
  box.innerHTML =
    '<div style="font-size:20px;font-weight:700;margin-bottom:4px">' + escapeHtml(String(d.count || 0)) +
      (d.count === 1 ? ' person matches' : ' people match') + ' right now</div>' +
    '<div class="config-desc" style="margin-bottom:8px">' + escapeHtml(d.quiet_definition || '') + ' ' +
      escapeHtml(d.left_out || '') + '</div>' +
    (d.count ? dataTable(['Who matches', 'Quiet for'], rows, '') : '') +
    '<div class="config-desc">' + escapeHtml(d.reentry || '') + ' The same count is what will enter when you turn the draft on.</div>';
}

function winBackRenderRules() {
  const rules = WIN_BACK_STATE.rules || [];
  if (!rules.length) {
    return '<div class="config-desc">No win-back has been saved on this account yet. ' +
      'Use the four steps above to save one as a draft.</div>';
  }
  const rows = rules.map(function (r) {
    const isOn = !!r.is_active;
    const badge = isOn ? '<span class="badge" style="background:var(--success,#16a34a);color:#fff">On</span>'
      : '<span class="badge">Draft</span>';
    const sel = r.id === WIN_BACK_STATE.selectedId;
    const cid = escapeHtmlAttr(r.id);
    return ['<strong>' + escapeHtml(r.name || 'Win-back') + '</strong>' +
        (sel ? ' <span class="config-desc">(showing report)</span>' : '') +
        '<div class="config-desc">' + escapeHtml(r.audience === 'old_leads' ? 'Old leads' : 'Past customers') +
        ' · quiet ' + escapeHtml(String(r.days || '')) + ' days' +
        (r.offer_campaign_name ? ' · offer: ' + escapeHtml(r.offer_campaign_name) : ' · no offer') + '</div>',
      badge,
      escapeHtml(String(r.entered_total || 0)) + ' entered',
      '<button type="button" class="btn btn-ghost btn-sm" onclick="winBackSelect(\'' + cid + '\')">Report</button> ' +
      '<button type="button" class="btn btn-ghost btn-sm" onclick="winBackToggle(\'' + cid + '\',' + (isOn ? 'false' : 'true') + ',this)">' +
        (isOn ? 'Pause' : 'Turn on') + '</button> ' +
      (isOn ? '<button type="button" class="btn btn-ghost btn-sm" onclick="winBackRunNow(\'' + cid + '\',this)">Check now</button> ' : '') +
      '<button type="button" class="btn btn-ghost btn-sm" onclick="switchTab(\'automation\')">Open in Rules</button>'];
  });
  return dataTable(['Win-back', 'Status', 'Entered', 'Actions'], rows, 'No win-backs yet.');
}

function renderWinBack() {
  const el = document.getElementById('winBackBody');
  if (!el) return;
  const templates = winBackTemplates();
  const offers = winBackOffers();
  const campaigns = offers.campaigns || [];
  const tplOpts = templates.map(function (t) {
    return '<option value="' + escapeHtmlAttr(t.id) + '">' + escapeHtml((t.code ? t.code + ' — ' : '') + t.name) + '</option>';
  }).join('');
  const offerOpts = '<option value="">No offer</option>' + campaigns.map(function (c) {
    return '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(c.name) + '</option>';
  }).join('');
  const offerNote = offers.connected
    ? (campaigns.length ? '' : '<div class="config-desc">No live IncentiveSwift campaigns right now — you can save with no offer.</div>')
    : '<div class="config-desc">Connect your IncentiveSwift account under Integration Center to offer a campaign — you can still save with no offer.</div>';

  el.innerHTML =
    '<div class="card" style="margin-bottom:14px"><div class="card-body">' +
      '<div style="font-weight:700;margin-bottom:8px">Build a win-back</div>' +
      '<div class="form-group"><label>1. Who</label>' +
        '<select id="wbAudience" onchange="updateWinBackPreview()">' +
          '<option value="past_customers">Past customers — people who have bought before</option>' +
          '<option value="old_leads">Old leads — people who have never bought</option>' +
        '</select></div>' +
      '<div class="form-group"><label>2. Quiet for</label>' +
        '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
        '<select id="wbDays" onchange="winBackOnDaysChange()" style="max-width:220px">' +
          '<option value="30">30 days</option>' +
          '<option value="60">60 days</option>' +
          '<option value="90">90 days</option>' +
          '<option value="custom">Custom number of days</option>' +
        '</select>' +
        '<input type="number" id="wbDaysCustom" min="1" max="3650" placeholder="Days" ' +
          'oninput="updateWinBackPreview()" style="max-width:120px;display:none">' +
        '</div></div>' +
      '<div class="form-group"><label>3. Offer</label>' +
        '<select id="wbOffer"' + (campaigns.length ? '' : ' disabled') + '>' + offerOpts + '</select>' +
        offerNote + '</div>' +
      '<div class="form-group"><label>4. Messages — choose a win-back template, then edit it</label>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<select id="wbTemplate" onchange="winBackPickTemplate()" style="max-width:360px">' +
          (tplOpts || '<option value="">(no win-back templates on this account yet)</option>') +
        '</select>' +
        '<button type="button" class="btn btn-ghost btn-sm" onclick="winBackAddStep()">Add a message</button>' +
        '</div></div>' +
      '<div id="wbSteps">' + winBackStepRowsHtml() + '</div>' +
      '<div class="card" id="wbPreview" style="margin:12px 0;background:var(--bg-secondary,#f8fafc)"><div class="card-body">' +
        '<div class="config-desc">Counting matching people...</div></div></div>' +
      '<button type="button" class="btn btn-primary" id="wbSaveBtn" onclick="winBackSave(this)">Save as draft automation</button>' +
      '<span class="config-desc" style="margin-left:8px">Saves a NORMAL automation in draft. Nothing sends until you turn it on.</span>' +
    '</div></div>' +

    '<div class="card" style="margin-bottom:14px"><div class="card-body">' +
      '<div style="font-weight:700;margin-bottom:8px">Your win-backs</div>' +
      '<div id="wbRules">' + winBackRenderRules() + '</div>' +
    '</div></div>' +

    '<div class="card"><div class="card-body">' +
      '<div style="font-weight:700;margin-bottom:8px">Win-back report</div>' +
      '<div id="wbReport"><div class="config-desc">Save or pick a win-back to see its report.</div></div>' +
    '</div></div>';

  if (templates.length) winBackPickTemplate();
}

async function winBackSave(btn) {
  const audience = winBackAudienceValue();
  const days = winBackDaysValue();
  if (!days || days < 1 || days > 3650) { toast('Choose how long a person must be quiet (1 to 3650 days).', 'error'); return; }
  const steps = winBackCollectSteps();
  if (!steps.length) { toast('Pick a win-back template (or add a message) before saving.', 'error'); return; }
  const offerSel = document.getElementById('wbOffer');
  const offer = offerSel && offerSel.value ? offerSel.value : '';
  if (btn) { btn.disabled = true; btn.textContent = 'Saving draft...'; }
  let res;
  try {
    res = await API.post('/win-back/rules', {
      audience: audience, days: days, offer_campaign_id: offer, steps: steps
    });
  } catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Save as draft automation'; }
    toast(e.message || String(e), 'error');
    return;
  }
  if (btn) { btn.disabled = false; btn.textContent = 'Save as draft automation'; }
  toast((res && res.message) || 'Win-back saved as a draft automation.', 'success');
  const id = res && res.rule && res.rule.id;
  await loadWinBack();
  if (id) { WIN_BACK_STATE.selectedId = id; renderWinBack(); loadWinBackReport(id); }
}

function winBackSelect(id) {
  WIN_BACK_STATE.selectedId = id;
  renderWinBack();
  loadWinBackReport(id);
}

async function winBackToggle(id, active, btn) {
  if (btn) btn.disabled = true;
  let res;
  try {
    res = await API.call('PATCH', '/win-back/rules/' + id, { is_active: !!active });
  } catch (e) {
    if (btn) btn.disabled = false;
    toast(e.message || String(e), 'error');
    return;
  }
  toast((res && res.message) || (active ? 'Turned on.' : 'Paused.'), 'success');
  WIN_BACK_STATE.selectedId = id;
  await loadWinBack();
  if (id) loadWinBackReport(id);
}

async function winBackRunNow(id, btn) {
  if (btn) { btn.disabled = true; btn.textContent = 'Checking...'; }
  let res;
  try {
    res = await API.post('/win-back/rules/' + id + '/run', {});
  } catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Check now'; }
    toast(e.message || String(e), 'error');
    return;
  }
  if (btn) { btn.disabled = false; btn.textContent = 'Check now'; }
  toast((res && res.message) || 'Checked.', 'success');
  await loadWinBack();
  loadWinBackReport(id);
}

async function loadWinBackReport(id) {
  const el = document.getElementById('wbReport');
  if (!el) return;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Reading the report...</div>';
  let d;
  try { d = await API.get('/win-back/rules/' + id + '/report'); }
  catch (e) {
    el.innerHTML = '<p style="color:var(--error)">Could not build the win-back report: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  const rule = d.rule || {};
  const revenueTotals = Array.isArray(d.revenue) ? d.revenue : [];
  const revText = revenueTotals.length
    ? revenueTotals.map(function (r) { return r.revenue; }).join(' + ')
    : '— (no revenue yet)';
  const tiles = '<div style="display:flex;gap:10px;flex-wrap:wrap;margin-bottom:12px">' +
    winBackTile('Entered', String(d.entered || 0)) +
    winBackTile('Replied', String(d.replied || 0)) +
    winBackTile('Booked', String(d.booked || 0)) +
    winBackTile('Bought', String(d.bought || 0)) +
    winBackTile('Revenue', revText) +
    '</div>';
  const people = Array.isArray(d.people) ? d.people : [];
  const rows = people.map(function (p) {
    const rev = Array.isArray(p.revenue) && p.revenue.length
      ? p.revenue.map(function (r) { return r.revenue; }).join(' + ') : '—';
    const yes = function (v) { return v ? '✓' : '—'; };
    return ['<strong>' + escapeHtml(p.name || '—') + '</strong>' +
        (p.email ? '<div class="config-desc">' + escapeHtml(p.email) + '</div>' : ''),
      escapeHtml(String(p.entered_at || '').slice(0, 10)),
      yes(p.replied), yes(p.booked), yes(p.bought), escapeHtml(rev)];
  });
  el.innerHTML =
    '<div class="config-desc" style="margin-bottom:8px">' +
      '<strong>' + escapeHtml(rule.name || 'Win-back') + '</strong> · ' +
      (rule.is_active ? 'On' : 'Draft') + ' · ' +
      escapeHtml(rule.audience_label || (rule.audience === 'old_leads' ? 'Old leads' : 'Past customers')) +
      ' · quiet ' + escapeHtml(String(rule.days || '')) + ' days' +
      (rule.offer_campaign_name ? ' · offer: ' + escapeHtml(rule.offer_campaign_name) : '') + '</div>' +
    tiles +
    (people.length
      ? dataTable(['Person', 'Entered', 'Replied', 'Booked', 'Bought', 'Revenue'], rows, 'No one has entered yet.')
      : '<div class="config-desc">No one has entered this win-back yet — the report is empty.</div>') +
    '<div class="config-desc" style="margin-top:8px">' + escapeHtml(d.scope || '') + '</div>';
}

function winBackTile(label, value) {
  return '<div style="flex:1;min-width:140px;background:var(--bg-card);border:1px solid var(--border);' +
    'border-radius:10px;padding:10px 14px"><div style="font-size:11px;color:var(--text-muted);' +
    'text-transform:uppercase;letter-spacing:.04em">' + escapeHtml(label) + '</div>' +
    '<div style="font-size:20px;font-weight:700">' + escapeHtml(value) + '</div></div>';
}
