/* CoreSwift console module: campaigns
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */



// ---------------------------------------------------------------- CAMPAIGNS
let CM_TAGS = [];
function cmCache() { return CM_TAGS; }

function campaignsShell() {
  return pageHeader('Campaigns', 'Marketing campaigns, their steps, triggers and enrollments',
    '<button class="btn btn-primary btn-sm" onclick="cmReviewRequest()">⭐ Review request</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="cmSyncTag()">⇄ Sync tag from FunnelSwift</button> ' +
    '<button class="btn btn-secondary btn-sm" onclick="cmBuildCampaign()">⚡ Build campaign</button> ' +
    '<button class="btn btn-ghost btn-sm" onclick="cmNewCampaign()">+ New Campaign</button>') +
  '<div id="cmContent"><div class="loading-wrap"><div class="spinner"></div> Loading campaigns...</div></div>';
}

// ── ASK FOR A REVIEW AFTER A WON DEAL (kanban t_a43781bc) ────────────────────────────────────────
// One call builds the whole sequence (an ask, a wait, one reminder) and arms the deal-won trigger.
// The wording is editable afterwards from the campaign's own steps; these are the defaults.
function cmReviewRequest() {
  showModal('Ask for a review after a won deal',
    '<p class="config-desc">When you mark a deal as <strong>won</strong>, that client is asked once for a review. If they do not reply, one reminder follows. A reply stops it, and an unsubscribe stops it for good.</p>' +
    '<div class="form-group"><label>Where do clients leave a review?</label>' +
    '<input type="text" id="rrUrl" placeholder="https://g.page/your-business/review"></div>' +
    '<div class="form-group"><label>Days before the reminder</label>' +
    '<input type="number" id="rrWait" value="3" min="1" max="30"></div>' +
    '<div class="form-group"><label>Campaign name (optional)</label>' +
    '<input type="text" id="rrName" placeholder="Review request"></div>' +
    '<p class="form-hint">The ask and the reminder carry your workspace name, logo and accent colour. You can preview both before anyone is written to.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmSubmitReview()">Build it</button>');
}
async function cmSubmitReview() {
  const url = (document.getElementById('rrUrl').value || '').trim();
  if (!url) { toast('Paste the web address where reviews are left', 'error'); return; }
  const body = {
    review_url: url,
    wait_days: parseInt(document.getElementById('rrWait').value, 10) || 3
  };
  const name = (document.getElementById('rrName').value || '').trim();
  if (name) body.name = name;
  try {
    await API.post('/campaigns/review-request', body);
    closeModal();
    toast('Review request ready — it starts when a deal is won', 'success');
    loadCampaignsTab();
  } catch (e) { toast('Could not build it: ' + e.message, 'error'); }
}

// One-shot builder: POST /api/campaigns/build creates a campaign + its email steps in a single call.
function cmBuildCampaign() {
  showModal('Build Campaign',
    '<div class="form-group"><label>Campaign name</label><input id="cbName" placeholder="Onboarding"></div>' +
    '<div class="form-group"><label>Description</label><input id="cbDesc" placeholder="Optional"></div>' +
    '<div class="form-group"><label>Step template name</label><input id="cbTpl" value="step-1"></div>' +
    '<div class="form-group"><label>Subject</label><input id="cbSubject" placeholder="Welcome"></div>' +
    '<div class="form-group"><label>Body</label><textarea id="cbBody" rows="4"></textarea></div>' +
    '<div class="form-group"><label>Delay (days)</label><input type="number" id="cbDelay" value="0" min="0"></div>' +
    '<p class="form-hint">POST /api/campaigns/build — creates the campaign and its first email step together.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmSubmitBuild()">Build</button>');
}
async function cmSubmitBuild() {
  const name = (document.getElementById('cbName').value || '').trim();
  const tpl = (document.getElementById('cbTpl').value || '').trim();
  const body = (document.getElementById('cbBody').value || '').trim();
  if (!name || !tpl || !body) { toast('Name, template name and body are required', 'error'); return; }
  try {
    await API.post('/campaigns/build', {
      name: name,
      description: (document.getElementById('cbDesc').value || '').trim() || null,
      steps: [{
        template_name: tpl,
        subject: (document.getElementById('cbSubject').value || '').trim() || null,
        body: body,
        delay_days: parseInt(document.getElementById('cbDelay').value, 10) || 0
      }]
    });
    closeModal(); toast('Campaign built', 'success'); loadCampaignsTab();
  } catch (e) { toast('Build failed: ' + e.message, 'error'); }
}

function mailGateScreen(ready, lane, what) {
  const l = mailLane(ready, lane);
  if (!l || l.ready) return null;
  return pageHeader(what, 'This feature sends or receives mail, so it needs one thing set up first',
      '<button class="btn btn-primary btn-sm" onclick="switchTab(\'inbox\')">Set it up</button> ' +
      '<button class="btn btn-secondary btn-sm" onclick="mailGateRetry()">I have just set it up</button>') +
    '<div class="card" style="border-left:3px solid #f59e0b">' +
    '<strong>' + escapeHtml(l.title || lane) + '</strong>' +
    '<div style="margin-top:8px">' + escapeHtml(l.reason || 'This lane is not ready.') + '</div>' +
    (l.action ? '<div style="margin-top:8px;opacity:.85"><strong>What to do:</strong> ' + escapeHtml(l.action) + '</div>' : '') +
    (l.identity ? '<div style="margin-top:8px;font-size:12.5px;opacity:.75">It will send or receive as <code>' + escapeHtml(String(l.identity)) + '</code>.</div>' : '') +
    '<div style="margin-top:12px"><button class="btn btn-primary btn-sm" onclick="switchTab(\'inbox\')">Open email setup</button></div>' +
    '<div style="margin-top:8px;font-size:12px;opacity:.7">Nothing has been broken by stopping here — no message was queued or sent.</div>' +
    '</div>';
}

async function mailGateRetry() {
  MAIL_READY = null;
  await loadMailReadiness(true);
  const t = document.querySelector('.nav-item.active, [data-tab].active');
  const id = t && t.getAttribute('data-tab');
  if (id && TAB_LOADERS[id]) TAB_LOADERS[id]();
  else if (id) switchTab(id);
}

async function loadCampaignsTab() {
  // Campaigns exist to send, and sending is the automation lane. Gate on the server's own answer.
  const ready = await loadMailReadiness();
  const blocked = mailGateScreen(ready, 'automation', 'Campaigns');
  if (blocked) { document.getElementById('tabPanels').innerHTML = blocked; return; }
  const el = document.getElementById('cmContent');
  if (!el) return;
  try {
    const camps = famList(await API.get('/campaigns'), 'campaigns');
    try { CM_TAGS = famList(await API.get('/tags'), 'tags'); } catch (_) { CM_TAGS = []; }
    const rows = camps.map(function (c) {
      return [
        fh(c.name),
        '<span class="badge ' + (c.status === 'active' ? 'badge-success' : 'badge-muted') + '">' + fh(c.status) + '</span>',
        fh(c.description),
        c.created_at ? new Date(c.created_at).toLocaleDateString() : '—',
        '<button class="btn btn-ghost btn-xs" onclick="cmToggle(\'' + c.id + '\',\'activate\')">Activate</button>' +
        '<button class="btn btn-ghost btn-xs" onclick="cmToggle(\'' + c.id + '\',\'pause\')">Pause</button>' +
        '<button class="btn btn-secondary btn-xs" onclick="cmDetails(\'' + c.id + '\')">Details</button>' +
        '<button class="btn btn-ghost btn-xs" onclick="cmDelete(\'' + c.id + '\')">Delete</button>'
      ];
    });
    el.innerHTML = dataTable(['Name', 'Status', 'Description', 'Created', 'Actions'], rows,
      'No campaigns yet — create one with “+ New Campaign”.') +
      '<div id="cmDetail" style="margin-top:16px"></div>';
  } catch (e) { famErr(el, 'Campaigns', e); }
}

function cmNewCampaign() {
  showModal('New Campaign',
    '<div class="form-group"><label>Name</label><input type="text" id="cmName"></div>' +
    '<div class="form-group"><label>Description</label><input type="text" id="cmDesc"></div>' +
    '<p class="form-hint">Steps are added from the campaign’s Details panel, where each step is saved with the campaign.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmCreateCampaign()">Create</button>');
}
async function cmCreateCampaign() {
  const name = (document.getElementById('cmName').value || '').trim();
  if (!name) { toast('Campaign name is required', 'error'); return; }
  try {
    await API.post('/campaigns', { name: name, description: (document.getElementById('cmDesc').value || '').trim() || null });
    closeModal(); toast('Campaign created', 'success'); loadCampaignsTab();
  } catch (e) { toast('Create failed: ' + e.message, 'error'); }
}
function cmToggle(id, action) {
  API.post('/campaigns/' + id + '/' + action, {})
    .then(function () { toast('Campaign ' + (action === 'activate' ? 'activated' : 'paused'), 'success'); loadCampaignsTab(); })
    .catch(function (e) { toast('Action failed: ' + e.message, 'error'); });
}
function cmDelete(id) {
  confirmThen('Delete this campaign?', function () {
    API.del('/campaigns/' + id)
      .then(function () { toast('Campaign deleted', 'success'); loadCampaignsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
async function cmDetails(id) {
  const el = document.getElementById('cmDetail');
  if (!el) return;
  CM_CURRENT = id;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading campaign detail...</div>';
  try {
    const d = await API.get('/campaigns/' + id);
    const camp = d.campaign || d;
    const steps = famList(d, 'steps');
    // The step editor reads the WHOLE row from here (subject, body, purpose, delay). Passing the body
    // through an inline onclick attribute would break on the first apostrophe in somebody's copy.
    CM_STEPS = {};
    steps.forEach(function (s) { CM_STEPS[s.id] = s; });
    const triggers = famList(await API.get('/campaigns/' + id + '/triggers'), 'triggers');
    const enrolls = famList(await API.get('/campaigns/' + id + '/enrollments'), 'enrollments');
    // The signature LIBRARY (kanban t_f88afff0): each sequence may sign differently. A failure here
    // must not hide the campaign, so it degrades to "workspace default" only.
    let sigList = [];
    try { sigList = (await API.get('/signatures')).signatures || []; } catch (e) { sigList = []; }
    let h = card('📢 ' + fh(camp.name) + ' — steps',
      '<div style="margin-bottom:10px"><button class="btn btn-primary btn-sm" onclick="cmNewStep(\'' + id + '\')">Add step</button></div>' +
      dataTable(['#', 'Template', 'Channel', 'Purpose', 'Copy', 'Subject', 'Delay (days)', 'Follow-up', 'Actions'],
        steps.map(function (s) {
          const written = (s.body || '').trim().length > 0;
          return [
            s.step_order,
            fh(s.template_name) +
              '<div style="margin-top:2px;font-size:11px;opacity:.65">' + fh(cmArmLabel(s.phase)) + '</div>',
            s.channel === 'sms'
              ? '<span class="badge badge-info">📱 Text</span>'
              : '<span class="badge badge-muted">✉ Email</span>',
            fh(s.purpose),
            written
              ? '<span class="badge badge-success">written</span>'
              : '<span class="badge badge-muted">EMPTY — awaiting copy</span>',
            fh(s.subject),
            s.delay_days,
            (s.branch_wait_hours ? '⏱ wait ' + s.branch_wait_hours + 'h, then branch' : 'fixed delay') +
              '<div style="margin-top:4px"><button class="btn btn-ghost btn-xs" data-cm-branch="' + s.step_order + '" onclick="cmBranchFromButton(this)">Flawless Follow-Up</button></div>',
            '<button class="btn btn-ghost btn-xs" onclick="cmEditStep(\'' + s.id + '\')">Edit</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="cmPreview(\'' + id + '\',' + s.step_order + ')">Preview</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="cmDeleteStep(\'' + id + '\',\'' + s.id + '\')">Delete</button>'
          ];
        }), 'This campaign has no steps yet.'));
    h += '<br>' + card('⭐ Review request after a won deal',
      '<p class="config-desc" style="margin:0 0 10px">Ask each client for a review the moment their deal is won, then remind them once. A reply stops the sequence; an unsubscribe stops it for good.</p>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:260px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Where reviews are left</label>' +
        '<input type="text" id="cmReviewUrl" placeholder="https://g.page/your-business/review" value="' + escapeHtml(camp.review_url || '') + '"></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="cmSaveReviewUrl(\'' + id + '\')">Save address</button>' +
        '<button class="btn ' + (camp.enrol_on_deal_won ? 'btn-ghost' : 'btn-primary') + ' btn-sm" onclick="cmToggleReview(\'' + id + '\',' + (camp.enrol_on_deal_won ? 'false' : 'true') + ')">' +
          (camp.enrol_on_deal_won ? '⏸ Stop asking on won deals' : '▶ Ask on won deals') + '</button>' +
        '<button class="btn btn-ghost btn-sm" onclick="cmPreview(\'' + id + '\',1)">Preview the ask</button>' +
        '<button class="btn btn-ghost btn-sm" onclick="cmPreview(\'' + id + '\',2)">Preview the reminder</button>' +
      '</div>' +
      '<div class="badge ' + (camp.enrol_on_deal_won ? 'badge-success' : 'badge-muted') + '" style="margin-top:10px">' +
        (camp.enrol_on_deal_won ? 'On — a won deal starts this sequence' : 'Off — deals close without asking') + '</div>' +
      '<div id="cmPreviewBox" style="margin-top:12px"></div>', '');
    // ── THE SEQUENCE'S SIGNATURE (kanban t_f88afff0) ────────────────────────────────────────────
    // "A different signature per automation": pick one here and every step of THIS sequence signs
    // with it; leave it on the default and the workspace signature follows the business record.
    h += '<br>' + card('✍️ Signature for this sequence',
      '<p class="config-desc" style="margin:0 0 10px">Every email in this sequence ends with this signature. Choose the workspace default, or give this sequence its own — two sequences can sign differently.</p>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:260px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Signature</label>' +
        '<select id="cmSignature"><option value="">Workspace default</option>' +
        sigList.map(function (sg) {
          return '<option value="' + escapeHtml(sg.id) + '"' + (sg.id === camp.signature_id ? ' selected' : '') + '>' +
            escapeHtml(sg.name) + (sg.is_default ? ' (workspace default)' : '') + '</option>';
        }).join('') + '</select></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="cmSaveSignature(\'' + id + '\')">Save signature</button>' +
      '</div>' +
      '<div class="badge ' + (camp.signature_id ? 'badge-success' : 'badge-muted') + '" style="margin-top:10px">' +
        (camp.signature_id ? 'This sequence carries its own signature' : 'This sequence uses the workspace default') + '</div>', '');
    // ── THE SEQUENCE'S SENDER (kanban t_198daf74; David's sender ruling 2026-12-22) ──────────────
    // The From name and From address every email in THIS sequence leaves as — "David Giraudy,
    // Publisher, Boca Luxe Ledger" from david@<newsletter domain>. Empty sends as the workspace
    // identity. The address must sit on a domain the workspace has verified.
    h += '<br>' + card('📇 Sender for this sequence',
      '<p class="config-desc" style="margin:0 0 10px">What recipients see in their inbox as the sender. Leave both empty to send as the workspace identity; fill them in and only this sequence sends as that name and address.</p>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:240px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">From name</label>' +
        '<input type="text" id="cmFromName" placeholder="David Giraudy, Publisher, Boca Luxe Ledger" value="' + escapeHtml(camp.from_name || '') + '"></div>' +
        '<div style="flex:1;min-width:240px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">From address</label>' +
        '<input type="text" id="cmFromAddr" placeholder="david@yourdomain.com" value="' + escapeHtml(camp.from_address || '') + '"></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="cmSaveSender(\'' + id + '\')">Save sender</button>' +
      '</div>' +
      '<div class="badge ' + ((camp.from_address || camp.from_name) ? 'badge-success' : 'badge-muted') + '" style="margin-top:10px">' +
        ((camp.from_address || camp.from_name) ? 'This sequence sends with its own sender' : 'This sequence sends as the workspace identity') + '</div>', '');
    // ── THE BOOKING CHAIN (kanban t_7ddbd0c4) ───────────────────────────────────────────────────
    // Three separate questions, so three separate switches: does a booking END this sequence, does
    // a booking START one, and does a recorded no-show offer a re-book. Each is a plain checkbox
    // in effect — the operator says yes or no and the server's event hooks honour it. Without these
    // controls the flags could only be set by SQL, which is not a product an operator can use.
    function cmFlagRow(field, label, hint, on) {
      return '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;padding:8px 0;border-top:1px solid var(--border)">' +
        '<div><div style="font-weight:600">' + fh(label) + '</div>' +
        '<div style="font-size:.8rem;color:var(--text-secondary)">' + fh(hint) + '</div></div>' +
        '<button class="btn ' + (on ? 'btn-ghost' : 'btn-secondary') + ' btn-sm" onclick="cmToggleBookingFlag(\'' + id + '\',\'' + field + '\',' + (on ? 'false' : 'true') + ')">' +
        (on ? 'On — turn off' : 'Off — turn on') + '</button></div>';
    }
    h += '<br>' + card('📅 Booking chain',
      '<p class="config-desc" style="margin:0 0 6px">How this sequence meets the booking calendar. A booking is the event every reminder is chasing, so it ends the chase and can start its own follow-up.</p>' +
      cmFlagRow('stop_on_booking', 'A confirmed booking ends this sequence',
        'Nobody keeps getting “book a demo” after they book.', !!camp.stop_on_booking) +
      cmFlagRow('enrol_on_booking', 'A confirmed booking starts this sequence',
        'Use on a confirmation campaign: the email they get the moment it is booked.', !!camp.enrol_on_booking) +
      cmFlagRow('enrol_on_no_show', 'A recorded no-show starts this sequence',
        'Use on a re-book campaign: one follow-up after an operator marks them a no-show.', !!camp.enrol_on_no_show),
      '');
    h += '<br>' + card('Triggers',
      dataTable(['Tag', 'Trigger type', 'Created', 'Actions'],
        triggers.map(function (t) {
          const tag = CM_TAGS.find(function (x) { return x.id === t.tag_id; });
          return [
            tag ? fh(tag.name) : fh(t.tag_id),
            fh(t.trigger_type),
            t.created_at ? new Date(t.created_at).toLocaleDateString() : '—',
            '<button class="btn btn-ghost btn-xs" onclick="cmDeleteTrigger(\'' + id + '\',\'' + t.id + '\')">Remove</button>'
          ];
        }), 'No triggers — enroll contacts automatically by tag below.') +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap;margin-top:12px">' +
        '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Tag</label>' +
        '<select id="cmTrigTag" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          (CM_TAGS.length ? CM_TAGS.slice(0, 300).map(function (t) { return '<option value="' + t.id + '">' + escapeHtml(t.name) + '</option>'; }).join('')
                          : '<option value="">No tags available</option>') +
        '</select></div>' +
        '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Trigger type</label>' +
        '<select id="cmTrigType" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
          '<option value="tag_assigned">Tag assigned</option><option value="contact_created">Contact created</option>' +
          '<option value="manual">Manual</option></select></div>' +
        '<button class="btn btn-primary btn-sm" onclick="cmAddTrigger(\'' + id + '\')">Add trigger</button>' +
      '</div>', '');
    // ── ONE REVIEW CARD, NOT TWO (kanban t_a43781bc) ───────────────────────────────────────────
    // A second card for this same switch was committed on top of this one by a parallel lane and
    // both rendered on the same screen with the SAME input id (`cmReviewUrl`), so `Save address`
    // read whichever field the browser found first. The richer card above — address, switch and a
    // preview of BOTH steps — is the one that stays; its switch already saves the address with the
    // flag in one call, because the server judges them as a pair.
    // ── FLAWLESS FOLLOW-UP (David, 2026-11-30) ────────────────────────────────────────────────
    // The rule list, the counts and the per-contact timeline all come from ONE read, so the screen
    // can never show counts from one moment beside a timeline from another.
    try {
      const fu = await API.get('/campaigns/' + id + '/followup');
      h += '<br>' + cmFollowupHtml(id, fu, steps);
      h += '<br>' + cmActivityHtml(fu);
      h += '<br>' + (await cmEngagementHtml(id));
    } catch (e) {
      h += '<br>' + card('🔀 Flawless Follow-Up',
        '<p class="config-desc">The follow-up rules could not be read: ' + fh(e.message) + '</p>', '');
    }
    h += '<br>' + card('Enrollments',
      dataTable(['Entity', 'Status', 'Step', 'Started', 'Actions'],
        enrolls.map(function (e2) {
          return [
            fh(e2.entity_type) + ' ' + String(e2.entity_id || '').slice(0, 8),
            fh(e2.status),
            (e2.current_step || 0) + '/' + (e2.total_steps || 0),
            e2.started_at ? new Date(e2.started_at).toLocaleDateString() : '—',
            '<button class="btn btn-ghost btn-xs" onclick="cmSetEnrollment(\'' + id + '\',\'' + e2.id + '\',\'completed\')">Complete</button>' +
            '<button class="btn btn-ghost btn-xs" onclick="cmSetEnrollment(\'' + id + '\',\'' + e2.id + '\',\'paused\')">Pause</button>'
          ];
        }), 'Nobody is enrolled in this campaign yet.'), '');
    el.innerHTML = h;
  } catch (e) { famErr(el, 'Campaign detail', e); }
}
// ── the review card's controls (kanban t_a43781bc) ───────────────────────────────────────────────
// Saving the address and arming the switch are separate controls because they answer separate
// questions: an operator who pastes a link has not necessarily decided to start asking.
async function cmSaveReviewUrl(cid) {
  const url = (document.getElementById('cmReviewUrl').value || '').trim();
  try {
    await API.patch('/campaigns/' + cid, { review_url: url });
    toast(url ? 'Review address saved' : 'Review address cleared', 'success');
    cmDetails(cid);
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
// ── the sequence's signature (kanban t_f88afff0) ────────────────────────────────────────────────
// '' means "workspace default" and is sent deliberately, because the server reads an empty string as
// CLEAR and an absent field as "leave it" — the two answers must not be the same request.
async function cmSaveSignature(cid) {
  const sel = document.getElementById('cmSignature');
  const val = sel ? (sel.value || '') : '';
  try {
    await API.patch('/campaigns/' + cid, { signature_id: val });
    toast(val ? 'Signature saved for this sequence' : 'This sequence uses the workspace default', 'success');
    cmDetails(cid);
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
// Saving the sequence's own sender (kanban t_198daf74). Both empty clears back to the workspace
// identity; the address is validated on the server, so an unverified domain comes back as the
// reason in the toast and nothing is saved.
async function cmSaveSender(cid) {
  const name = ((document.getElementById('cmFromName') || {}).value || '').trim();
  const addr = ((document.getElementById('cmFromAddr') || {}).value || '').trim();
  try {
    await API.patch('/campaigns/' + cid, { from_address: addr, from_name: name });
    toast((addr || name) ? 'Sender saved for this sequence' : 'This sequence sends as the workspace identity', 'success');
    cmDetails(cid);
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
// Toggling one booking-chain flag. One field per call, so the answer the operator gave is the only
// thing that changes (kanban t_7ddbd0c4).
async function cmToggleBookingFlag(cid, field, next) {
  const body = {};
  body[field] = next === true || next === 'true';
  try {
    await API.patch('/campaigns/' + cid, body);
    toast(body[field] ? 'Booking chain: on' : 'Booking chain: off', 'success');
    cmDetails(cid);
  } catch (e) { toast('Could not save: ' + e.message, 'error'); }
}
async function cmToggleReview(cid, next) {
  const url = (document.getElementById('cmReviewUrl').value || '').trim();
  const body = { enrol_on_deal_won: next };
  if (next && url) body.review_url = url;
  try {
    await API.patch('/campaigns/' + cid, body);
    toast(next ? 'A won deal now starts this sequence' : 'Won deals no longer start it', 'success');
    cmDetails(cid);
  } catch (e) { toast('Could not switch it: ' + e.message, 'error'); }
}
// The preview is the runner's own renderer, so what is shown here is what is sent.
async function cmPreview(cid, step) {
  const box = document.getElementById('cmPreviewBox');
  if (!box) return;
  box.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Rendering the message...</div>';
  try {
    const p = await API.get('/campaigns/' + cid + '/preview?step=' + step);
    box.innerHTML =
      '<div class="card" style="padding:0;overflow:hidden">' +
        '<div style="padding:10px 14px;border-bottom:1px solid var(--border)"><strong>Subject:</strong> ' + fh(p.subject) + '</div>' +
        '<div style="padding:14px">' + (p.html || '') + '</div>' +
      '</div>' +
      '<div style="margin-top:8px;font-size:12.5px;opacity:.8">This is the message that will be sent' +
        (p.would_be_blocked ? ' — except this address is currently suppressed, so nothing would go out: ' + fh(p.blocked_reason || '') : '') +
      '.</div>';
  } catch (e) {
    box.innerHTML = '<p class="config-desc">Could not render the message: ' + fh(e.message) + '</p>';
  }
}
/// What arm of the journey a step belongs to, in the words an operator uses.
function cmArmLabel(phase) {
  return ({ post_booking: 'on booking', post_noshow: 'after a no-show' })[phase] || 'reminder ladder';
}
async function cmEditStep(stepId) {
  const s = CM_STEPS[stepId] || {};
  const isSms = s.channel === 'sms';
  showModal('Edit step — ' + fh(s.template_name || ''),
    '<div class="form-group"><label>Send as</label>' +
      '<select id="csChannel"><option value="email"' + (isSms ? '' : ' selected') + '>Email</option>' +
      '<option value="sms"' + (isSms ? ' selected' : '') + '>Text message (SMS)</option></select>' +
      '<div class="form-hint">A text sends the body to the contact\'s phone number; the subject is not used.</div></div>' +
    '<div class="form-group"><label>Purpose (one line, shown in the list)</label><input type="text" id="csPurpose" value="' + escapeHtml(s.purpose || '') + '"></div>' +
    '<div class="form-group"><label>Subject (email only)</label><input type="text" id="csSubject" value="' + escapeHtml(s.subject || '') + '"></div>' +
    '<div class="form-group"><label>Body — the email itself, or the text message</label>' +
      '<textarea id="csBody" rows="14" style="width:100%;font-family:inherit;resize:vertical">' + escapeHtml(s.body || '') + '</textarea>' +
      '<div class="form-hint">Paste the copy here. {{first_name}} becomes the person\'s first name and {{demo_link}} becomes your booking link — both are filled in when the mail goes out. An empty body sends nothing: the sequence stops at that step instead of mailing a blank.</div></div>' +
    '<div class="form-group"><label>Delay (days)</label><input type="number" id="csDelay" value="' + (s.delay_days || 0) + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmSaveStep(\'' + stepId + '\')">Save</button>');
}
async function cmSaveStep(stepId) {
  try {
    // Empty strings are sent as they are, never folded into null: the server's UPDATE uses COALESCE,
    // so a null would KEEP the old value and a writer could add a subject but never clear one.
    await API.patch('/campaigns/steps/' + stepId, {
      channel: document.getElementById('csChannel').value,
      purpose: (document.getElementById('csPurpose').value || '').trim(),
      subject: (document.getElementById('csSubject').value || '').trim(),
      body: document.getElementById('csBody').value || '',
      delay_days: parseInt(document.getElementById('csDelay').value, 10)
    });
    closeModal(); toast('Step updated', 'success');
    if (STATE.activeTab === 'campaigns') loadCampaignsTab();
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
function cmDeleteStep(cid, stepId) {
  confirmThen('Delete this step?', function () {
    API.del('/campaigns/steps/' + stepId)
      .then(function () { toast('Step deleted', 'success'); cmDetails(cid); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
async function cmAddTrigger(cid) {
  const tagId = document.getElementById('cmTrigTag').value;
  if (!tagId) { toast('Pick a tag first', 'error'); return; }
  try {
    await API.post('/campaigns/' + cid + '/triggers', {
      tag_id: tagId, trigger_type: document.getElementById('cmTrigType').value
    });
    toast('Trigger added', 'success'); cmDetails(cid);
  } catch (e) { toast('Add trigger failed: ' + e.message, 'error'); }
}
function cmDeleteTrigger(cid, triggerId) {
  confirmThen('Remove this trigger?', function () {
    API.del('/campaigns/triggers/' + triggerId)
      .then(function () { toast('Trigger removed', 'success'); cmDetails(cid); })
      .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
  });
}
function cmSetEnrollment(cid, enrollmentId, status) {
  API.patch('/campaigns/enrollments/' + enrollmentId, { status: status })
    .then(function () { toast('Enrollment ' + status, 'success'); cmDetails(cid); })
    .catch(function (e) { toast('Update failed: ' + e.message, 'error'); });
}

// ── FLAWLESS FOLLOW-UP (David, 2026-11-30) ────────────────────────────────────────────────────
// Follow up differently depending on what the person actually did. The console reads ONE endpoint
// (GET /api/campaigns/{id}/followup) for the rules, the counts and the per-contact timeline, and
// writes the rule as a whole (PUT .../followup/branches), so a half-saved rule cannot exist.
let CM_CURRENT = null;
/// The step rows of the campaign open in the detail panel, keyed by id, so the editor can prefill the
/// body without pushing copy through an attribute.
let CM_STEPS = {};

function cmBranchLabel(c) {
  return ({ clicked: 'Clicked a link', opened: 'Opened but did not click',
            no_open: 'No open and no click', replied: 'Replied', no_open_within: 'Did not open' })[c] || c;
}

function cmStepName(steps, n) {
  const s = (steps || []).find(function (x) { return x.step_order === n; });
  return 'Step ' + n + (s && s.subject ? ' — ' + s.subject : '');
}

function cmFollowupHtml(cid, fu, steps) {
  const counts = fu.counts || {};
  const rules = fu.rules || [];
  const rows = rules.map(function (r) {
    return [
      cmStepName(steps, r.step_order),
      (r.wait_hours || 0) + ' hours',
      (r.branches || []).map(function (b) {
        return cmBranchLabel(b.condition) + ' &rarr; ' +
          (b.next_step_order ? cmStepName(steps, b.next_step_order) : 'stop the sequence');
      }).join('<br>'),
      '<button class="btn btn-ghost btn-xs" data-cm-branch="' + r.step_order + '" onclick="cmBranchFromButton(this)">Change</button>' +
      '<button class="btn btn-ghost btn-xs" data-cm-clear="' + r.step_order + '" onclick="cmClearBranchFromButton(this)">Remove</button>'
    ];
  });
  return card('🔀 Flawless Follow-Up',
    '<p class="config-desc">Follow up differently depending on what the person actually did. After a step is sent, wait the window you set, then read what they did with THAT message: a click, an open, or silence. The next step follows the branch that fits — so somebody who opened but did not click gets a different angle two days later, and somebody who never opened gets a plainer nudge. A reply stops the sequence so a person can answer, and an opt-out always wins.</p>' +
    '<div style="display:flex;gap:20px;flex-wrap:wrap;margin:8px 0 12px;font-size:.9rem">' +
      '<div><strong>' + (counts.entered || 0) + '</strong> decisions made</div>' +
      '<div><strong>' + (counts.active || 0) + '</strong> still running</div>' +
      '<div><strong>' + (counts.completed || 0) + '</strong> completed</div>' +
      '<div><strong>' + (counts.stopped || 0) + '</strong> stopped by a reply</div>' +
      '<div><strong>' + (counts.unsubscribed || 0) + '</strong> opted out</div>' +
    '</div>' +
    dataTable(['Decision point', 'Wait', 'Then', 'Actions'], rows,
      'No branches yet. Use the Flawless Follow-Up button on a step — for example: opened but did not click, two days later a different angle.') +
    '<div style="margin-top:10px"><button class="btn btn-secondary btn-sm" data-cm-branch="0" onclick="cmBranchFromButton(this)">+ Add branch</button> ' +
    '<button class="btn btn-ghost btn-sm" data-cm-runnow="1" onclick="cmRunNowFromButton(this)">Check now</button></div>', '');
}

function cmActivityHtml(fu) {
  const rows = (fu.activity || []).map(function (a) {
    return [
      fh(a.contact_name),
      fh(a.contact_email || '—'),
      'Step ' + a.decision_step,
      fh(cmBranchLabel(a.condition)),
      a.next_step_order ? ('Step ' + a.next_step_order) : 'Stopped',
      fh(a.reason || ''),
      a.at ? new Date(a.at).toLocaleString() : '—'
    ];
  });
  return card('Who went where, and why',
    dataTable(['Contact', 'Email', 'After step', 'What they did', 'Next', 'Why', 'When'], rows,
      'Nobody has reached a decision point yet.'), '');
}

async function cmEngagementHtml(cid) {
  let list = [];
  try { list = famList(await API.get('/campaigns/' + cid + '/engagement-triggers'), 'triggers'); } catch (_) { list = []; }
  const rows = list.map(function (t) {
    return [
      fh(cmBranchLabel(t.trigger_type)),
      t.link_contains ? fh(t.link_contains) : '—',
      t.wait_hours ? (t.wait_hours + ' hours') : '—',
      '<button class="btn btn-ghost btn-xs" data-cm-ei="' + t.id + '" onclick="cmDeleteEngagementFromButton(this)">Remove</button>'
    ];
  });
  return card('Start this campaign when they act',
    '<p class="config-desc">Enrol a contact into this campaign when they open an email, click a link (optionally one specific link), reply, or stay silent for a number of hours. The enrolment writer is the same one a tag uses, so an opt-out is honoured before anybody is added.</p>' +
    dataTable(['When they', 'Link contains', 'Silence'], rows, 'No engagement triggers on this campaign.') +
    '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap;margin-top:12px">' +
      '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">When they</label>' +
      '<select id="ceType" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">' +
        '<option value="opened">Open an email</option><option value="clicked">Click a link</option>' +
        '<option value="replied">Reply</option><option value="no_open_within">Do not open for…</option></select></div>' +
      '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Link contains (optional)</label>' +
      '<input id="ceLink" placeholder="pricing" style="padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<div><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Hours (silence)</label>' +
      '<input type="number" id="ceHours" value="24" min="1" style="width:90px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>' +
      '<button class="btn btn-primary btn-sm" data-cm-ea="1" onclick="cmAddEngagementFromButton(this)">Add trigger</button>' +
    '</div>', '');
}

function cmBranchFromButton(el) {
  const n = parseInt(el.getAttribute('data-cm-branch'), 10) || 0;
  cmBranch(CM_CURRENT, n);
}
function cmClearBranchFromButton(el) {
  cmClearBranch(CM_CURRENT, parseInt(el.getAttribute('data-cm-clear'), 10) || 1);
}
function cmRunNowFromButton() { cmRunNow(CM_CURRENT); }
function cmDeleteEngagementFromButton(el) {
  cmDeleteEngagement(CM_CURRENT, el.getAttribute('data-cm-ei'));
}
function cmAddEngagementFromButton() { cmAddEngagement(CM_CURRENT); }

async function cmBranch(cid, stepOrder) {
  try {
    const d = await API.get('/campaigns/' + cid);
    const steps = famList(d, 'steps');
    if (!steps.length) { toast('Add a step first — a branch needs a step to send.', 'error'); return; }
    const orders = steps.map(function (s) { return s.step_order; }).sort(function (a, b) { return a - b; });
    const from = (stepOrder && stepOrder > 0) ? stepOrder : orders[0];
    const later = orders.filter(function (n) { return n > from; });
    if (!later.length) { toast('This needs a later step to branch to. Add another step first.', 'error'); return; }
    let existing = {};
    try {
      const fu = await API.get('/campaigns/' + cid + '/followup');
      existing = (fu.rules || []).find(function (r) { return r.step_order === from; }) || {};
    } catch (_) { existing = {}; }
    const cur = {};
    (existing.branches || []).forEach(function (b) { cur[b.condition] = b.next_step_order; });
    const opts = function (sel) {
      return later.map(function (n) {
        return '<option value="' + n + '"' + (sel === n ? ' selected' : '') + '>' + escapeHtml(cmStepName(steps, n)) + '</option>';
      }).join('');
    };
    showModal('Flawless Follow-Up — after step ' + from,
      '<p class="config-desc">Wait after this step is sent, then choose the next step from what the person did with it. Leave an outcome empty to ignore it.</p>' +
      '<div class="form-group"><label>Wait (hours)</label><input type="number" id="fuWait" min="1" max="1440" value="' + (existing.wait_hours || 48) + '"></div>' +
      '<div class="form-group"><label>If they clicked a link, send</label><select id="fuClicked"><option value="">— do not branch on clicks —</option>' + opts(cur.clicked) + '</select></div>' +
      '<div class="form-group"><label>If they opened it but did not click, send</label><select id="fuOpened"><option value="">— do not branch on opens —</option>' + opts(cur.opened) + '</select></div>' +
      '<div class="form-group"><label>If they did neither (silence), send</label><select id="fuSilent"><option value="">— end the sequence on silence —</option>' + opts(cur.no_open) + '</select></div>' +
      '<p class="form-hint">A reply always stops the sequence. An opt-out always wins. A contact is only ever in one branch of one step.</p>',
      '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
      '<button class="btn btn-primary" data-cm-save="' + from + '" onclick="cmSaveBranchFromButton(this)">Save branch</button>');
  } catch (e) { toast('Could not open the branch editor: ' + e.message, 'error'); }
}

function cmSaveBranchFromButton(el) {
  cmSaveBranch(CM_CURRENT, parseInt(el.getAttribute('data-cm-save'), 10) || 1);
}

async function cmSaveBranch(cid, from) {
  const wait = parseInt((document.getElementById('fuWait') || {}).value, 10) || 0;
  const pick = function (id) {
    const v = (document.getElementById(id) || {}).value;
    return v ? parseInt(v, 10) : null;
  };
  const clicked = pick('fuClicked'), opened = pick('fuOpened'), silent = pick('fuSilent');
  if (!clicked && !opened && !silent) { toast('Pick at least one outcome to follow up on.', 'error'); return; }
  const branches = [];
  if (clicked) branches.push({ condition: 'clicked', next_step_order: clicked, label: 'Clicked a link' });
  if (opened) branches.push({ condition: 'opened', next_step_order: opened, label: 'Opened, did not click' });
  if (silent) branches.push({ condition: 'no_open', next_step_order: silent, label: 'No open or click' });
  branches.push({ condition: 'replied', next_step_order: null, label: 'Replied — stop the sequence' });
  try {
    await API.put('/campaigns/' + cid + '/followup/branches',
      { step_order: from, wait_hours: wait, branches: branches });
    closeModal(); toast('Branch saved', 'success'); cmDetails(cid);
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

function cmClearBranch(cid, step) {
  confirmThen('Remove the branch after step ' + step + '?', function () {
    API.del('/campaigns/' + cid + '/followup/branches/' + step)
      .then(function () { toast('Branch removed', 'success'); cmDetails(cid); })
      .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
  });
}

function cmRunNow(cid) {
  API.post('/campaigns/' + cid + '/followup/run-now', {})
    .then(function (r) {
      const n = (r && r.decisions_due) || 0;
      toast(n + ' waiting contact(s) will be decided within a minute', 'success');
    })
    .catch(function (e) { toast('Could not queue the check: ' + e.message, 'error'); });
}

function cmAddEngagement(cid) {
  const type = (document.getElementById('ceType') || {}).value || 'opened';
  const link = ((document.getElementById('ceLink') || {}).value || '').trim();
  const hours = parseInt((document.getElementById('ceHours') || {}).value, 10) || 24;
  const body = { trigger_type: type };
  if (type === 'clicked' && link) body.link_contains = link;
  if (type === 'no_open_within') body.wait_hours = hours;
  API.post('/campaigns/' + cid + '/engagement-triggers', body)
    .then(function (r) {
      toast((r && r.message) || 'Trigger added', 'success');
      cmDetails(cid);
    })
    .catch(function (e) { toast('Add failed: ' + e.message, 'error'); });
}

function cmDeleteEngagement(cid, triggerId) {
  confirmThen('Remove this engagement trigger?', function () {
    API.del('/campaigns/engagement-triggers/' + triggerId)
      .then(function () { toast('Trigger removed', 'success'); cmDetails(cid); })
      .catch(function (e) { toast('Remove failed: ' + e.message, 'error'); });
  });
}
function cmSyncTag() {
  showModal('Sync a tag from FunnelSwift',
    '<p class="config-desc">Creates/updates the tag locally from a FunnelSwift tag name (POST /api/campaigns/sync-tag).</p>' +
    '<div class="form-group"><label>Tag name</label><input type="text" id="stTagName" placeholder="sp-biz-zh-interested"></div>' +
    '<div class="form-group"><label>Action</label><select id="stTagAction">' +
      '<option value="create">Create</option><option value="update">Update</option><option value="delete">Delete</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmSyncTagSubmit()">Sync</button>');
}
async function cmSyncTagSubmit() {
  const name = (document.getElementById('stTagName').value || '').trim();
  if (!name) { toast('Tag name is required', 'error'); return; }
  try {
    await API.post('/campaigns/sync-tag', {
      tag_name: name, action: document.getElementById('stTagAction').value, source: 'coreswift-ui'
    });
    closeModal(); toast('Tag synced', 'success'); loadCampaignsTab();
  } catch (e) { toast('Sync failed: ' + e.message, 'error'); }
}
// Add a step to a campaign: POST /api/campaigns/steps carries campaign_id in the body.
function cmNewStep(cid) {
  showModal('Add Step',
    '<div class="form-group"><label>Send as</label>' +
      '<select id="cnsChannel"><option value="email" selected>Email</option>' +
      '<option value="sms">Text message (SMS)</option></select>' +
      '<div class="form-hint">A text sends the body to the contact\'s phone number; the subject is not used.</div></div>' +
    '<div class="form-group"><label>Template name (internal title)</label><input id="cnsTemplate" value="step-' + Date.now() + '"></div>' +
    '<div class="form-group"><label>Purpose (one line, shown in the list)</label><input id="cnsPurpose" placeholder="e.g. Welcome + demo link"></div>' +
    '<div class="form-group"><label>Subject (email only)</label><input id="cnsSubject" placeholder="Welcome"></div>' +
    '<div class="form-group"><label>Body — the email itself, or the text message</label><textarea id="cnsBody" rows="4"></textarea></div>' +
    '<div class="form-group"><label>Delay (days)</label><input type="number" id="cnsDelay" value="0" min="0"></div>' +
    '<p class="form-hint">POST /api/campaigns/steps — steps must exist before a campaign can be activated.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmAddStep(\'' + cid + '\')">Add</button>');
}
async function cmAddStep(cid) {
  const template_name = (document.getElementById('cnsTemplate').value || '').trim();
  const body = (document.getElementById('cnsBody').value || '').trim();
  if (!template_name || !body) { toast('Template name and body are required', 'error'); return; }
  try {
    await API.post('/campaigns/steps', {
      campaign_id: cid,
      channel: document.getElementById('cnsChannel').value,
      template_name: template_name,
      purpose: (document.getElementById('cnsPurpose').value || '').trim() || null,
      subject: (document.getElementById('cnsSubject').value || '').trim() || null,
      body: body,
      delay_days: parseInt(document.getElementById('cnsDelay').value, 10) || 0
    });
    closeModal(); toast('Step added', 'success'); cmDetails(cid);
  } catch (e) { toast('Add failed: ' + e.message, 'error'); }
}
TAB_RENDERERS['campaigns'] = campaignsShell;
TAB_LOADERS['campaigns'] = loadCampaignsTab;