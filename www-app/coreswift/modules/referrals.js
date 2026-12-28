/* CoreSwift console module: referrals (kanban t_7b2f3629)
 *
 * The referral programme of one workspace:
 *   - what earns the reward: the referred person books, or the referred person buys
 *   - the reward: one of this workspace's OWN IncentiveSwift campaigns (the same dropdown the
 *     automation editor uses; unconnected = the referral request still works with no reward)
 *   - the ready-made "Job done" automation, OFF until the operator turns it on:
 *     review request after 1 day, one reminder after 4 days, referral request after 7 days
 *   - one personal referral link per customer, and the list of who referred whom
 *
 * Everything it reads and writes is this workspace's own rows (the server takes the account from
 * the session/credential — no screen value is trusted as a workspace).
 */

let REF_DATA = null;
let REF_IS_CAMPAIGNS = [];
let REF_IS_CONNECTED = false;

function plural(n, one, many) { return (n === 1 ? '1 ' + one : (n || 0) + ' ' + many); }

function refMoneyRow(label, value) { return '<span><span class="config-desc">' + label + ':</span> <strong>' + value + '</strong></span>'; }

async function refLoad() {
  const el = document.getElementById('refBody');
  if (el) el.innerHTML = '<div class="config-desc">Loading…</div>';
  try {
    REF_DATA = await API.get('/referrals');
  } catch (e) {
    if (el) el.innerHTML = '<div class="config-desc">Could not load referrals: ' + escapeHtml((e && e.message) || String(e)) + '</div>';
    return;
  }
  // The IncentiveSwift campaign list is the workspace's own connected account's active campaigns —
  // the SAME list the automation step's dropdown reads.
  REF_IS_CAMPAIGNS = [];
  REF_IS_CONNECTED = false;
  try {
    const st = await API.get('/incentiveswift/status');
    REF_IS_CONNECTED = !!(st && st.connected);
    REF_IS_CAMPAIGNS = (st && (st.campaigns || [])) || [];
  } catch (_) { /* the reward simply cannot be picked until IncentiveSwift answers */ }
  refRender();
}

function refSelectedCampaign() {
  return (REF_DATA && REF_DATA.settings && REF_DATA.settings.incentiveswift_campaign_id) || '';
}

function refCampaignOptions(selected) {
  const s = String(selected || '');
  let out = '<option value="">No reward — the referral request still works</option>';
  REF_IS_CAMPAIGNS.forEach(function (c) {
    out += '<option value="' + escapeHtmlAttr(c.id) + '"' + (c.id === s ? ' selected' : '') + '>' +
      escapeHtml(String(c.name || c.id)) + '</option>';
  });
  if (s && !REF_IS_CAMPAIGNS.some(function (c) { return c.id === s; })) {
    // The saved campaign is no longer active (or IncentiveSwift is unreachable): say so instead of
    // silently showing "No reward".
    out += '<option value="' + escapeHtmlAttr(s) + '" selected>' +
      escapeHtml(((REF_DATA.settings && REF_DATA.settings.incentiveswift_campaign_name) || 'Saved campaign') + ' (not active now)') +
      '</option>';
  }
  return out;
}

function refRender() {
  const el = document.getElementById('refBody');
  if (!el || !REF_DATA) return;
  const d = REF_DATA;
  const s = d.settings || {};
  const counts = d.counts || {};
  const auto = d.automation || {};

  const trigger = s.reward_trigger === 'books' ? 'books' : 'buys';
  const rewardReady = !!s.reward_ready;

  const settingsCard =
    '<div class="card" style="padding:14px;border:1px solid var(--border);border-radius:10px;margin-bottom:14px">' +
      '<h4 style="margin:0 0 8px">What earns the reward</h4>' +
      '<div class="config-desc" style="margin-bottom:8px">A referred person counts once. When they ' +
      (trigger === 'books' ? 'book' : 'buy') + ', the customer who sent them earns ONE reward. ' +
      'Rewards are for referrals only — a review request never offers one.</div>' +
      '<div style="display:flex;gap:16px;flex-wrap:wrap;margin-bottom:10px">' +
        '<label style="display:flex;gap:6px;align-items:center;cursor:pointer"><input type="radio" name="refTrigger" value="buys"' + (trigger === 'buys' ? ' checked' : '') + '> The referred person buys</label>' +
        '<label style="display:flex;gap:6px;align-items:center;cursor:pointer"><input type="radio" name="refTrigger" value="books"' + (trigger === 'books' ? ' checked' : '') + '> The referred person books</label>' +
      '</div>' +
      '<div class="form-group"><label>The reward (an IncentiveSwift campaign)</label>' +
        '<select id="refCampaign"' + (REF_IS_CONNECTED ? '' : ' disabled') + '>' + refCampaignOptions(s.incentiveswift_campaign_id) + '</select>' +
        '<div class="config-desc">' + (REF_IS_CONNECTED
          ? (REF_IS_CAMPAIGNS.length
              ? 'One of this workspace\'s own connected IncentiveSwift campaigns.'
              : 'IncentiveSwift is connected but has no active campaign right now — the referral request still works without a reward.')
          : 'IncentiveSwift is not connected. The referral link and the referral request still work — there is just no reward to give until you connect it and pick a campaign.') +
        '</div></div>' +
      '<button class="btn btn-primary btn-sm" onclick="refSaveSettings()">Save settings</button>' +
      ' <span class="config-desc" id="refSaveNote"></span>' +
    '</div>';

  const autoCard =
    '<div class="card" style="padding:14px;border:1px solid var(--border);border-radius:10px;margin-bottom:14px">' +
      '<h4 style="margin:0 0 6px">' + escapeHtml(auto.name || 'Job done automation') + '</h4>' +
      '<div class="config-desc" style="margin-bottom:8px">' + escapeHtml(auto.schedule || '') + '</div>' +
      '<div class="config-desc" style="margin-bottom:10px">' +
        (auto.active
          ? '<strong>ON</strong> — marking a job done starts it. The review request goes to EVERY customer.'
          : '<strong>DRAFT — nothing is sent.</strong> It becomes live the moment you turn it on.') +
      '</div>' +
      '<button class="btn ' + (auto.active ? 'btn-secondary' : 'btn-primary') + ' btn-sm" onclick="refToggleAutomation(' + (auto.active ? 'false' : 'true') + ')">' +
        (auto.active ? 'Turn it off (back to draft)' : 'Turn it on') + '</button>' +
    '</div>';

  const linkCard =
    '<div class="card" style="padding:14px;border:1px solid var(--border);border-radius:10px;margin-bottom:14px">' +
      '<h4 style="margin:0 0 6px">A personal referral link for a customer</h4>' +
      '<div class="config-desc" style="margin-bottom:8px">Find the customer; the link is theirs alone. ' +
      'Someone who joins through it is tied to that customer, and the reward is theirs when that person ' +
      (trigger === 'books' ? 'books' : 'buys') + '.</div>' +
      '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<input type="text" id="refContactSearch" placeholder="Search a customer by name or email…" style="flex:1;min-width:200px">' +
        '<button class="btn btn-secondary btn-sm" onclick="refFindContact()">Find</button>' +
      '</div>' +
      '<div id="refContactResults" style="margin-top:8px"></div>' +
      '<div id="refLinkBox" style="margin-top:8px"></div>' +
    '</div>';

  const rows = (d.referrals || []).map(function (r) {
    const who = escapeHtml(String(r.referrer_name || 'A customer'));
    const friend = escapeHtml(String(r.referred_name || r.referred_email || '—'));
    return [who, friend, escapeHtml(String(r.referred_email || '—')), escapeHtml(String(r.sentence || r.status || ''))];
  });
  const listCard =
    '<div class="card" style="padding:14px;border:1px solid var(--border);border-radius:10px">' +
      '<h4 style="margin:0 0 6px">Referrals</h4>' +
      '<div class="config-desc" style="margin-bottom:8px">' +
        plural(counts.pending, 'waiting', 'waiting') + ' · ' + plural(counts.qualified, 'qualified', 'qualified') + ' · ' +
        plural(counts.rewards, 'reward earned', 'rewards earned') + ' · ' + plural(counts.self_referrals, 'self-referral', 'self-referrals') + ' (earn nothing)</div>' +
      (rows.length
        ? dataTable(['Referred by', 'Friend', 'Email', 'What happened'], rows, '')
        : '<div class="config-desc">No referrals yet. Share a customer\'s personal link — a referral appears here the moment someone joins through it.</div>') +
    '</div>';

  el.innerHTML = settingsCard + autoCard + linkCard + listCard;
}

async function refSaveSettings() {
  const note = document.getElementById('refSaveNote');
  const picked = document.querySelector('input[name="refTrigger"]:checked');
  const trigger = picked ? picked.value : 'buys';
  const campaign = (document.getElementById('refCampaign') || {}).value || '';
  const body = { reward_trigger: trigger };
  const current = refSelectedCampaign();
  if (campaign) body.incentiveswift_campaign_id = campaign;
  else if (current) body.clear_campaign = true;
  if (note) note.textContent = 'Saving…';
  try {
    await API.put('/referrals/settings', body);
    toast('Referral settings saved', 'success');
    await refLoad();
  } catch (e) {
    if (note) note.textContent = '';
    toast('Could not save: ' + ((e && e.message) || e), 'error');
  }
}

async function refToggleAutomation(active) {
  try {
    await API.post('/referrals/automation', { active: !!active });
    toast(active ? 'The Job done automation is ON' : 'The Job done automation is back in draft — nothing sends', 'success');
    await refLoad();
  } catch (e) { toast('Could not change it: ' + ((e && e.message) || e), 'error'); }
}

async function refFindContact() {
  const box = document.getElementById('refContactResults');
  const q = ((document.getElementById('refContactSearch') || {}).value || '').trim();
  if (!box) return;
  if (!q) { box.innerHTML = '<div class="config-desc">Type a name or email first.</div>'; return; }
  box.innerHTML = '<div class="config-desc">Searching…</div>';
  try {
    const d = await API.get('/contacts?search=' + encodeURIComponent(q) + '&limit=10');
    const list = (d && (d.contacts || d)) || [];
    if (!list.length) { box.innerHTML = '<div class="config-desc">No customer matches that.</div>'; return; }
    box.innerHTML = list.map(function (c) {
      const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || 'Contact';
      return '<div style="display:flex;gap:8px;align-items:center;padding:4px 0;border-bottom:1px solid var(--border)">' +
        '<span style="flex:1">' + escapeHtml(name) + ' <span class="config-desc">' + escapeHtml(String(c.email || '')) + '</span></span>' +
        '<button class="btn btn-secondary btn-xs" onclick="refGetLink(\'' + escapeHtml(String(c.id)) + '\')">Get link</button></div>';
    }).join('');
  } catch (e) { box.innerHTML = '<div class="config-desc">Could not search: ' + escapeHtml((e && e.message) || String(e)) + '</div>'; }
}

async function refGetLink(contactId) {
  const box = document.getElementById('refLinkBox');
  if (!box) return;
  box.innerHTML = '<div class="config-desc">Making the link…</div>';
  try {
    const d = await API.post('/referrals/link', { contact_id: contactId });
    box.innerHTML = '<div class="config-desc">Personal referral link — this customer\'s own; share it with them:</div>' +
      '<div style="display:flex;gap:6px;margin-top:4px">' +
        '<input type="text" id="refLinkValue" value="' + escapeHtmlAttr(d.url || '') + '" readonly style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" onclick="refCopyLink()">Copy</button>' +
      '</div>' +
      '<div class="config-desc">' + (d.referrals || 0) + ' referral(s) sent · ' + (d.rewards || 0) + ' reward(s) earned</div>';
  } catch (e) { box.innerHTML = '<div class="config-desc">Could not make the link: ' + escapeHtml((e && e.message) || String(e)) + '</div>'; }
}

function refCopyLink() {
  const el = document.getElementById('refLinkValue');
  if (!el) return;
  el.select();
  try { document.execCommand('copy'); toast('Link copied', 'success'); } catch (_) { /* the field is selected for a manual copy */ }
}

TAB_RENDERERS['referrals'] = function () {
  return pageHeader('Referrals',
    'A personal referral link for each customer, the one reward a referral earns, and the ready-made review + referral request automation.') +
    '<div class="config-desc" id="refGuideLine" style="margin:-4px 0 12px">' +
      'Mark a job done on a deal or a booking to start the review + referral requests; each customer\'s ' +
      'personal link is under "A personal referral link for a customer" below. The same is on the API ' +
      '(<code>/api/v1/referrals</code>, <code>/api/v1/job-done</code>) and the MCP door ' +
      '(<code>coreswift_list_referrals</code>, <code>coreswift_mark_job_done</code>).' +
    '</div>' +
    '<div id="refBody"><div class="config-desc">Loading…</div></div>';
};

TAB_LOADERS['referrals'] = function () { refLoad(); };
