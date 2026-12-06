/* CoreSwift console module: mail-compliance
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


/* ==========================================================================================
 * MAIL COMPLIANCE (kanban t_bec0f198)
 * ------------------------------------------------------------------------------------------
 * Everything this account sends passes one gate: transactional (receipts, password resets)
 * cannot be opted out of but is still refused to a known-bad address; notification and bulk
 * mail can be stopped. This page is the screen for that gate: what was sent, what the provider
 * did with it, who has asked this account to stop, and the two downloads a customer takes to an
 * address-verification service.
 *
 * Two things the panel refuses to fake:
 *   * A RATE with no mail behind it. Over an account that has sent nothing, the API reports
 *     `no_events_yet` and the tiles say so — never a red "0.0% delivered".
 *   * A CEILING without the number. The complaint rate is shown against the 0.3% limit the
 *     mailbox providers actually enforce, because the limit is the actionable fact.
 * ========================================================================================== */

window.MC = { rows: [] };

var MC_CLASSES = [
  { id: 'all', label: 'Everything except receipts' },
  { id: 'bulk', label: 'Campaigns and sequences only' },
  { id: 'notification', label: 'Notifications only' }
];

TAB_RENDERERS['mail-compliance'] = function () {
  return pageHeader(
    'Mail compliance',
    'What this account sent, what the provider did with it, and who asked us to stop',
    '<button class="btn btn-secondary btn-sm" data-ops="mc-refresh" onclick="mcLoad()">↻ Reload</button>'
  ) + '<div id="mcWrap"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>';
};
TAB_LOADERS['mail-compliance'] = async function () { await mcLoad(); };

function mcEsc(v) { return escapeHtml(v == null ? '' : String(v)); }

function mcTile(label, value, note) {
  return '<div class="stat-tile" style="flex:1 1 150px;min-width:150px">' +
    '<div class="stat-label" style="font-size:12px;color:var(--text-muted)">' + mcEsc(label) + '</div>' +
    '<div class="stat-value" style="font-size:22px;font-weight:700">' + mcEsc(value) + '</div>' +
    (note ? '<div class="form-hint" style="margin:2px 0 0">' + mcEsc(note) + '</div>' : '') +
    '</div>';
}

async function mcLoad() {
  var wrap = document.getElementById('mcWrap');
  if (!wrap) return;
  var ov = null, list = [];
  try {
    ov = await API.get('/mail-compliance/overview');
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p>Delivery evidence could not be read: ' +
      mcEsc(e.message) + '</p></div></div>';
    return;
  }
  try {
    var r = await API.get('/mail-compliance/suppressions');
    list = (r && r.suppressions) || [];
  } catch (e) {
    wrap.innerHTML = '<div class="card"><div class="card-body"><p>The do-not-mail list could not be read: ' +
      mcEsc(e.message) + '</p></div></div>';
    return;
  }
  var cp = null;
  try {
    cp = await API.get('/mail-compliance/unsubscribe-page');
  } catch (e) { cp = null; }
  MC.copy = cp;
  var lanes = null;
  try {
    lanes = await API.get('/mail-compliance/domains');
  } catch (e) { lanes = null; }
  MC.lanes = lanes;
  MC.rows = list;
  mcRender(ov || {}, list, wrap);
}

function mcRender(ov, list, wrap) {
  var rates = ov.rates || {};
  var tiles = '';
  if (rates.no_events_yet) {
    tiles = mcTile('Mail sent (30 days)', String(rates.sent || 0), 'No delivery events yet — rates appear once the provider reports.');
  } else {
    // The percentage tiles divide by MAIL SENT, but a provider only ever reports on part of it —
    // measured live 2026-12-02 on the operator's own account: 27 sent, 10 delivered, 0 bounced, so
    // this screen read "Delivered 37% / 10 messages" with no hint that 17 messages had no verdict at
    // all. Read cold, that is "your sending is broken", and the owner has no way to tell otherwise.
    // Count the quiet ones out loud, so the number explains itself instead of alarming.
    var awaiting = Math.max(0, (rates.sent || 0) -
      ((rates.delivered || 0) + (rates.bounced || 0) + (rates.complained || 0) +
       (rates.dropped || 0) + (rates.failed || 0)));
    // Every sent message must land in exactly ONE bucket: delivered, bounced, complained, refused
    // (dropped/failed — the provider never tried) or awaiting a report. The refused bucket is only
    // drawn when it is non-zero, so an account whose mail is fine keeps the pane short; when it is
    // non-zero the owner can see WHY delivered is short instead of guessing.
    var refused = (rates.dropped || 0) + (rates.failed || 0);
    tiles =
      mcTile('Mail sent (30 days)', String(rates.sent || 0)) +
      mcTile('Delivered', (rates.delivery_rate || 0) + '%',
        String(rates.delivered || 0) + ' of ' + String(rates.sent || 0) + ' sent') +
      mcTile('Awaiting the provider\u2019s report', String(awaiting),
        'Sent, with no delivery or bounce event yet — not a failure, and it fills in as reports arrive') +
      mcTile('Bounced', (rates.bounce_rate || 0) + '%', String(rates.bounced || 0) + ' messages') +
      (refused > 0 ? mcTile('Refused before delivery', String(refused),
        'The provider would not try these — usually an address that cannot exist') : '') +
      mcTile('Complained', (rates.complaint_rate || 0) + '%',
        'Ceiling ' + (rates.complaint_rate_ceiling || 0.3) + '% — above it, mailbox providers start refusing this sender');
  }
  tiles += mcTile('On the do-not-mail list', String(ov.suppressed || 0),
    String(ov.suppressed_last_30d || 0) + ' added in the last 30 days');
  // OUR OWN CHECKS ARE NOT CUSTOMER MAIL (2026-12-04). Harness traffic to reserved test addresses
  // (probe-…@example.invalid and friends) can only ever bounce, so counting it here once made the
  // operator's pane read "35.7% delivered" on a domain whose customer mail was fine. The server
  // now leaves that class out of every bucket; this line says so, because a number that silently
  // changed is the same trust problem as one that alarmed for no reason.
  if ((rates.test_messages_excluded || 0) > 0) {
    tiles += mcTile('Test messages excluded', String(rates.test_messages_excluded),
      'Sent by our own checks to reserved test addresses. Left out of the rates above — a test address can only bounce.');
  }
  // OUR DELIVERY SINKS ARE NOT CUSTOMERS EITHER (2026-12-05). A proof harness addresses
  // `nobody-sink+…@<customer-domain>`, which looks like a real recipient but never reports a
  // delivery — counting it once held this pane at 32% on a domain whose customer mail was fine.
  if ((rates.sink_messages_excluded || 0) > 0) {
    tiles += mcTile('Sink messages excluded', String(rates.sink_messages_excluded),
      'Sent to our own delivery sinks while testing. Left out of the rates above — a sink never reports a delivery.');
  }

  var options = MC_CLASSES.map(function (c) {
    return '<option value="' + mcEsc(c.id) + '">' + mcEsc(c.label) + '</option>';
  }).join('');

  var form = '<div class="card">' +
    '<div class="card-header">Stop mailing an address</div>' +
    '<div class="card-body">' +
    '<p class="form-hint">Adding an address here stops the mail this account sends to it. A receipt or a ' +
    'password reset still goes out — the law exempts those — but nothing else will.</p>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap;align-items:flex-end">' +
    '<div class="form-group" style="margin:0;flex:1 1 260px">' +
    '<label class="form-label" for="mcAddress">Email address</label>' +
    '<input class="form-input" id="mcAddress" type="email" autocomplete="off" placeholder="person@example.com" ' +
    'onkeydown="if(event.key===\'Enter\'){event.preventDefault();mcAdd();}"></div>' +
    '<div class="form-group" style="margin:0;flex:0 1 220px">' +
    '<label class="form-label" for="mcClass">What to stop</label>' +
    '<select class="form-input" id="mcClass">' + options + '</select></div>' +
    '<button class="btn btn-primary" data-ops="mc-add" onclick="mcAdd()">Add to list</button>' +
    '</div></div></div>';

  var rows = list.map(function (r) {
    var when = String(r.created_at || '').replace('T', ' ').slice(0, 19);
    return '<tr>' +
      '<td>' + mcEsc(r.address) + '</td>' +
      '<td>' + mcEsc(r.mail_class) + '</td>' +
      '<td>' + mcEsc(r.reason) + '</td>' +
      '<td>' + mcEsc(r.source || '—') + '</td>' +
      '<td>' + mcEsc(when) + '</td>' +
      '<td><button class="btn btn-ghost btn-sm" data-ops="mc-remove" onclick="mcRemove(\'' +
        mcEsc(r.id) + '\')">Remove</button></td>' +
      '</tr>';
  }).join('');

  var table = list.length
    ? '<div class="card"><div class="table-wrap"><table><thead><tr>' +
      '<th>Address</th><th>Stops</th><th>Why</th><th>Source</th><th>Added</th><th></th>' +
      '</tr></thead><tbody>' + rows + '</tbody></table></div></div>'
    : '<div class="card"><div class="card-body"><div class="empty-state">' +
      '<div class="empty-icon">🛡️</div><h3>Nobody has asked this account to stop</h3>' +
      '<p>An unsubscribe, a hard bounce or a spam complaint adds an address here automatically.</p>' +
      '</div></div></div>';

    var L = MC.lanes || {};
    function laneChip(state) {
      var map = {
        active: ['#065f46', '#d1fae5', 'Verified'],
        waiting_on_records: ['#92400e', '#fef3c7', 'Waiting on records'],
        needs_a_domain: ['#374151', '#e5e7eb', 'Add a domain first'],
        not_set_up: ['#374151', '#e5e7eb', 'Not set up']
      };
      var c = map[state] || map.not_set_up;
      return '<span style="font-size:11px;font-weight:700;color:' + c[0] + ';background:' + c[1] +
        ';border-radius:10px;padding:2px 8px">' + c[2] + '</span>';
    }
    function laneRecords(hint) {
      if (!hint || !hint.length) return '';
      return '<div style="margin-top:8px"><table style="width:100%;font-size:12px"><thead><tr>' +
        '<th style="text-align:left">Type</th><th style="text-align:left">Name</th>' +
        '<th style="text-align:left">Value</th></tr></thead><tbody>' +
        hint.map(function (r) {
          return '<tr><td>' + mcEsc(r.record) + '</td><td style="word-break:break-all">' +
            mcEsc(r.name) + '</td><td style="word-break:break-all;color:#555">' + mcEsc(r.value) + '</td></tr>';
        }).join('') + '</tbody></table></div>';
    }
    var inboxRows = (L.inbox || []).map(function (d) {
      return '<div style="display:flex;gap:8px;align-items:center;padding:6px 0">' +
        '<strong>' + mcEsc(d.domain) + '</strong>' + laneChip(d.verified ? 'active' : 'waiting_on_records') +
        '<span class="form-hint" style="margin:0">' + mcEsc(d.provider || '') + '</span></div>';
    }).join('') || '<p class="form-hint">No domain added yet. Add one under Private email to start the inbox lane.</p>';
    var autoL = L.automation || {};
    var calL = L.calendar || {};
    var canEditLanes = !!(L.can_edit);
    var lanesCard = '<div class="card"><div class="card-header">Your domains \u2014 three lanes</div><div class="card-body">' +
      '<p class="form-hint">One domain, three jobs. Each lane is offered only once its own records verify, so a control can never send from the wrong address.</p>' +
      '<div style="display:grid;gap:14px">' +
      '<div><div style="display:flex;gap:8px;align-items:center"><strong>Inbox</strong></div>' + inboxRows + '</div>' +
      '<div style="border-top:1px solid #eee;padding-top:10px"><div style="display:flex;gap:8px;align-items:center">' +
      '<strong>Automation</strong>' + laneChip(autoL.state) + '<span class="form-hint" style="margin:0">' + mcEsc(autoL.host || '') + '</span></div>' +
      '<p class="form-hint">' + mcEsc(autoL.why || '') + '</p>' + laneRecords(autoL.records_hint) + '</div>' +
      '<div style="border-top:1px solid #eee;padding-top:10px"><div style="display:flex;gap:8px;align-items:center">' +
      '<strong>Calendar</strong>' + laneChip(calL.state) + '<span class="form-hint" style="margin:0">' + mcEsc(calL.host || '') + '</span></div>' +
      '<p class="form-hint">' + mcEsc(calL.why || '') + '</p>' + laneRecords(calL.records_hint) + '</div>' +
      (canEditLanes ? '<div style="border-top:1px solid #eee;padding-top:10px;display:grid;gap:8px">' +
        '<label class="form-label">Automation host<input class="form-input" id="mcLaneAutomation" value="' + mcEsc(autoL.host || '') + '"></label>' +
        '<label class="form-label">Calendar host<input class="form-input" id="mcLaneCalendar" value="' + mcEsc(calL.host || '') + '"></label>' +
        '<div><button class="btn btn-secondary btn-sm" data-ops="mc-save-lanes" onclick="mcSaveLanes()">Save lane names</button></div>' +
        '</div>' : '') +
      '</div></div></div>';
    var eff = (MC.copy && MC.copy.effective) || {};
  // cp is mcLoad's LOCAL; mcRender reads the stored copy on the module-global MC.
  var cpy = MC.copy || {};
  var canEdit = !!(MC.copy && MC.copy.can_edit);
  var nCamp = (MC.copy && MC.copy.campaigns) || 0;
  var copyCard = '<div class="card"><div class="card-header">The opt-out page: your words</div><div class="card-body">' +
    '<p class="form-hint">This is what a person sees when they click unsubscribe. Leave a box empty to use the platform\u2019s wording for that line.</p>' +
    // ONE FOOTER FOR EVERY EMAIL (David, 2026-11-23): the wording below is read by the single
    // compliance gate every outgoing message passes, so editing it here changes every email at once —
    // nothing has to be re-edited per template.
    '<h4 style="margin:18px 0 6px">The footer on every email you send</h4>' +
    '<p class="form-hint" style="margin-top:0">Applies to every campaign, sequence and notification on this account. The opt-out link itself is generated per recipient and is never edited.</p>' +
    '<div class="form-group"><label>Link wording</label>' +
      '<input id="cpFooterLabel" placeholder="Stop these emails"' + (canEdit ? '' : ' readonly title="Read only — ask the account owner to change this"') + ' value="' + escapeHtml((cpy.footer && cpy.footer.link_label) || '') + '">' +
      '<span class="form-hint">The words on the unsubscribe link. Empty uses \u201cStop these emails\u201d.</span></div>' +
    '<div class="form-group"><label>One line above the link (optional)</label>' +
      '<input id="cpFooterReason" placeholder="You are receiving this because you signed up at our site."' + (canEdit ? '' : ' readonly title="Read only — ask the account owner to change this"') + ' value="' + escapeHtml((cpy.footer && cpy.footer.reason_line) || '') + '">' +
      '<span class="form-hint">Why they are receiving it. Leave empty for no line.</span></div>' +
    (canEdit ? (
      '<div style="display:grid;gap:10px">' +
      '<label class="form-label">Title<input class="form-input" id="mcCopyTitle" value="' + mcEsc(eff.title || '') + '"></label>' +
      '<label class="form-label">Explanation<input class="form-input" id="mcCopyIntro" value="' + mcEsc(eff.intro || '') + '"></label>' +
      '<label class="form-label">Label on the stop-everything box<input class="form-input" id="mcCopyAll" value="' + mcEsc(eff.all_label || '') + '"></label>' +
      '<label class="form-label">Button label<input class="form-input" id="mcCopyButton" value="' + mcEsc(eff.button_label || '') + '"></label>' +
      '<label class="form-label">After they submit \u2014 title<input class="form-input" id="mcCopyDoneTitle" value="' + mcEsc(eff.done_title || '') + '"></label>' +
      '<label class="form-label">After they submit \u2014 message<input class="form-input" id="mcCopyDoneBody" value="' + mcEsc(eff.done_body || '') + '"></label>' +
      '<div><button class="btn btn-primary btn-sm" data-ops="mc-save-copy" onclick="mcSaveCopy()">Save page wording</button></div>' +
      '</div>'
    ) : '<p class="form-hint">Only the account owner or an admin can change this page.</p>') +
    '<p class="form-hint" style="margin-top:10px">Campaigns appear on that page automatically from this account\u2019s own list \u2014 ' +
    nCamp + ' campaign' + (nCamp === 1 ? '' : 's') + ' today, each with its own checkbox, plus a stop-everything choice.</p>' +
    '</div></div>';


  wrap.innerHTML = '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:16px">' + tiles + '</div>' +
    lanesCard + copyCard + form + table + '<div class="card"><div class="card-header">Downloads</div><div class="card-body">' +
    '<p class="form-hint">The file is this account\u2019s own.</p>' +
    '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
    '<button class="btn btn-secondary btn-sm" data-ops="mc-csv-addresses" ' +
    'onclick="mcDownload(\'/mail-compliance/addresses.csv\',\'contact-addresses.csv\')">⬇ Every contact address (CSV)</button>' +
    '</div>' +
    // No download for the do-not-mail list, and no button that pretends otherwise: the route answers
    // 410 by design (a file of people who asked not to be mailed is a liability with no operational
    // use). Measured live 2026-12-02 — the old control rendered and the click answered "Could not
    // download that file (410)". The card says what is true instead.
    '<p class="form-hint" style="margin-top:10px">The do-not-mail list stays on this screen: every entry is shown masked with its reason and when it arrived, and the list cannot be downloaded. The contact-address file above is the one to take to an address checker.</p>' +
    '</div></div></div>';
}

async function mcSaveLanes() {
  function v(id) { var el = document.getElementById(id); return el ? el.value.trim() : ''; }
  try {
    await API.put('/mail-compliance/domains', {
      automation_host: v('mcLaneAutomation'), calendar_host: v('mcLaneCalendar')
    });
    toast('Lane names saved');
    if (typeof mcLoad === 'function') mcLoad();
  } catch (e) { toast(e.message || 'Could not save the lane names', 'error'); }
}

async function mcSaveCopy() {
  function v(id) {
    var el = document.getElementById(id);
    return el ? el.value.trim() : '';
  }
  try {
    var r = await API.put('/mail-compliance/unsubscribe-page', {
      link_label: (document.getElementById('cpFooterLabel') || {}).value || '',
      reason_line: (document.getElementById('cpFooterReason') || {}).value || '',
      title: v('mcCopyTitle'), intro: v('mcCopyIntro'),
      all_label: v('mcCopyAll'), button_label: v('mcCopyButton'),
      done_title: v('mcCopyDoneTitle'), done_body: v('mcCopyDoneBody')
    });
    if (r && r.effective) { MC.copy = MC.copy || {}; MC.copy.effective = r.effective; }
    toast('Opt-out page wording saved');
  } catch (e) {
    toast(e.message || 'Could not save the wording', 'error');
  }
}

async function mcAdd() {
  var addrEl = document.getElementById('mcAddress');
  var clsEl = document.getElementById('mcClass');
  var address = ((addrEl && addrEl.value) || '').trim();
  if (address.indexOf('@') < 1) {
    toast('Enter the email address to stop mailing', 'error');
    if (addrEl) addrEl.focus();
    return;
  }
  try {
    // `reason` is a fixed vocabulary on the server (manual / unsubscribed / hard_bounce /
    // complaint / provider). An address added HERE was added by hand, so it is 'manual' — never
    // a free-text note, which the column's CHECK would refuse.
    await API.post('/mail-compliance/suppressions', {
      address: address,
      mail_class: (clsEl && clsEl.value) || 'all',
      reason: 'manual'
    });
    toast('Added ' + address + ' to the do-not-mail list', 'success');
    if (addrEl) addrEl.value = '';
    await mcLoad();
  } catch (e) {
    toast('Could not add that address: ' + e.message, 'error');
  }
}

async function mcRemove(id) {
  var row = null;
  for (var i = 0; i < MC.rows.length; i++) {
    if (String(MC.rows[i].id) === String(id)) { row = MC.rows[i]; break; }
  }
  var label = row ? row.address : 'this address';
  if (typeof confirm === 'function' &&
      !confirmThen('Remove ' + label + ' from the do-not-mail list? Mail to them may resume.')) return;
  try {
    await API.del('/mail-compliance/suppressions/' + encodeURIComponent(id));
    toast('Removed ' + label + ' from the do-not-mail list', 'success');
    await mcLoad();
  } catch (e) {
    toast('Could not remove that address: ' + e.message, 'error');
  }
}

async function mcDownload(path, filename) {
  try {
    // The route is behind the session, so a plain link would be an anonymous request and be
    // refused: fetch it with the token and hand the browser a blob, like the attachment downloads.
    var res = await fetch('/api' + path, { headers: { 'Authorization': 'Bearer ' + STATE.token } });
    if (!res.ok) { toast('Could not download that file (' + res.status + ')', 'error'); return; }
    var blob = await res.blob();
    var url = URL.createObjectURL(blob);
    var a = document.createElement('a');
    a.href = url; a.download = filename;
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(function () { URL.revokeObjectURL(url); }, 5000);
  } catch (e) {
    toast(e.message, 'error');
  }
}