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
    '<p class="form-hint">The ask and the reminder carry your account name, logo and accent colour. You can preview both before anyone is written to.</p>',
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
  // The path is spelled out per action (a template literal, not a concatenated suffix) so the
  // ui-coverage watch reads each door as a real call site instead of a runtime-built URL.
  const url = action === 'activate'
    ? `/campaigns/${id}/activate`
    : `/campaigns/${id}/pause`;
  API.post(url, {})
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
    // must not hide the campaign, so it degrades to "account default" only.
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
            (written
              ? '<span class="badge badge-success">written</span>'
              : '<span class="badge badge-muted">EMPTY — awaiting copy</span>') +
              (s.link_issue ? '<div style="margin-top:4px;color:#ef4444;font-size:11px">⚠ ' + fh(s.link_issue) + '</div>' : ''),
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
    // with it; leave it on the default and the account signature follows the business record.
    h += '<br>' + card('✍️ Signature for this sequence',
      '<p class="config-desc" style="margin:0 0 10px">Every email in this sequence ends with this signature. Choose the account default, or give this sequence its own — two sequences can sign differently.</p>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:260px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Signature</label>' +
        '<select id="cmSignature"><option value="">Account default</option>' +
        sigList.map(function (sg) {
          return '<option value="' + escapeHtml(sg.id) + '"' + (sg.id === camp.signature_id ? ' selected' : '') + '>' +
            escapeHtml(sg.name) + (sg.is_default ? ' (account default)' : '') + '</option>';
        }).join('') + '</select></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="cmSaveSignature(\'' + id + '\')">Save signature</button>' +
      '</div>' +
      '<div class="badge ' + (camp.signature_id ? 'badge-success' : 'badge-muted') + '" style="margin-top:10px">' +
        (camp.signature_id ? 'This sequence carries its own signature' : 'This sequence uses the account default') + '</div>', '');
    // ── THE SEQUENCE'S SENDER (kanban t_198daf74; David's sender ruling 2026-12-22) ──────────────
    // The From name and From address every email in THIS sequence leaves as — "David Giraudy,
    // Publisher, Boca Luxe Ledger" from david@<newsletter domain>. Empty sends as the account
    // identity. The address must sit on a domain the account has verified.
    h += '<br>' + card('📇 Sender for this sequence',
      '<p class="config-desc" style="margin:0 0 10px">What recipients see in their inbox as the sender. Leave both empty to send as the account identity; fill them in and only this sequence sends as that name and address.</p>' +
      '<div style="display:flex;gap:8px;align-items:flex-end;flex-wrap:wrap">' +
        '<div style="flex:1;min-width:240px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">From name</label>' +
        '<input type="text" id="cmFromName" placeholder="David Giraudy, Publisher, Boca Luxe Ledger" value="' + escapeHtml(camp.from_name || '') + '"></div>' +
        '<div style="flex:1;min-width:240px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">From address</label>' +
        '<input type="text" id="cmFromAddr" placeholder="david@yourdomain.com" value="' + escapeHtml(camp.from_address || '') + '"></div>' +
        '<button class="btn btn-secondary btn-sm" onclick="cmSaveSender(\'' + id + '\')">Save sender</button>' +
      '</div>' +
      '<div class="badge ' + ((camp.from_address || camp.from_name) ? 'badge-success' : 'badge-muted') + '" style="margin-top:10px">' +
        ((camp.from_address || camp.from_name) ? 'This sequence sends with its own sender' : 'This sequence sends as the account identity') + '</div>', '');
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
// '' means "account default" and is sent deliberately, because the server reads an empty string as
// CLEAR and an absent field as "leave it" — the two answers must not be the same request.
async function cmSaveSignature(cid) {
  const sel = document.getElementById('cmSignature');
  const val = sel ? (sel.value || '') : '';
  try {
    await API.patch('/campaigns/' + cid, { signature_id: val });
    toast(val ? 'Signature saved for this sequence' : 'This sequence uses the account default', 'success');
    cmDetails(cid);
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}
// Saving the sequence's own sender (kanban t_198daf74). Both empty clears back to the account
// identity; the address is validated on the server, so an unverified domain comes back as the
// reason in the toast and nothing is saved.
async function cmSaveSender(cid) {
  const name = ((document.getElementById('cmFromName') || {}).value || '').trim();
  const addr = ((document.getElementById('cmFromAddr') || {}).value || '').trim();
  try {
    await API.patch('/campaigns/' + cid, { from_address: addr, from_name: name });
    toast((addr || name) ? 'Sender saved for this sequence' : 'This sequence sends as the account identity', 'success');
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
// ── INCENTIVESWIFT CAMPAIGN PICKER (kanban t_e85434ec) ─────────────────────────────────────────
// The toolbar's "Add IncentiveSwift campaign" opens the connected account's ACTIVE campaigns
// (names only) and inserts the campaign name at the cursor as a linked chip. The chip's link box
// (right panel) is the SAME tracked-link model: the words shown, the tag a click adds, the
// automation to start. The step stores the campaign id through the link row; the current name +
// URL resolve at SEND time, and an ended campaign pauses the message instead of mailing a dead link.
let CM_EDIT = null;

function cmBodyEl() { return document.getElementById('csBody'); }

function cmBodyLoad(body) {
  const el = cmBodyEl();
  if (!el) return;
  cmBodyFill(el, body || '', CM_EDIT ? CM_EDIT.links : []);
  el.addEventListener('keydown', function (ev) {
    if (ev.key === 'Enter') { ev.preventDefault(); document.execCommand('insertText', false, '\n'); }
  });
  el.addEventListener('paste', function (ev) {
    ev.preventDefault();
    const t = (ev.clipboardData || window.clipboardData).getData('text/plain');
    document.execCommand('insertText', false, t);
  });
  function remember() {
    const sel = window.getSelection();
    if (CM_EDIT && sel && sel.rangeCount && el.contains(sel.getRangeAt(0).commonAncestorContainer)) {
      CM_EDIT.savedRange = sel.getRangeAt(0).cloneRange();
    }
  }
  el.addEventListener('keyup', remember);
  el.addEventListener('mouseup', remember);
}

function cmBodyFill(el, body, links) {
  const byId = {};
  (links || []).forEach(function (l) { byId[l.id] = l; });
  el.innerHTML = '';
  const re = new RegExp(CM_TOKEN_RE.source, 'g');
  let last = 0, m;
  while ((m = re.exec(body)) !== null) {
    if (m.index > last) el.appendChild(document.createTextNode(body.slice(last, m.index)));
    el.appendChild(cmLinkSpan(m[1], byId[m[1]]));
    last = m.index + m[0].length;
  }
  if (last < body.length) el.appendChild(document.createTextNode(body.slice(last)));
}

const CM_TOKEN_RE = /\{\{incentiveswift_campaign:([0-9a-fA-F-]{36})\}\}/g;

function cmLinkSpan(linkId, link) {
  const sp = document.createElement('span');
  sp.className = 'cm-clink';
  sp.setAttribute('contenteditable', 'false');
  sp.setAttribute('data-link-id', linkId);
  sp.setAttribute('tabindex', '0');
  sp.setAttribute('role', 'link');
  sp.style.cssText = 'display:inline;padding:0 3px;border-radius:4px;text-decoration:underline;cursor:pointer;background:rgba(99,102,241,.18);color:var(--accent,#8ab4ff)';
  const camp = link && link.campaign;
  const ended = camp && (camp.ended || (camp.status && camp.status !== 'active'));
  sp.textContent = link
    ? (cmLinkWords(link) || (camp && camp.name) || 'Campaign')
    : 'Missing campaign link';
  if (ended) {
    sp.style.background = 'rgba(239,68,68,.22)';
    sp.title = 'This IncentiveSwift campaign has ended — the message will pause instead of sending';
  } else {
    sp.title = 'IncentiveSwift campaign — click to edit the link';
  }
  sp.addEventListener('click', function (ev) { ev.preventDefault(); ev.stopPropagation(); cmLinkSelect(linkId); });
  sp.addEventListener('keydown', function (ev) {
    if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); cmLinkSelect(linkId); }
  });
  return sp;
}

function cmLinkWords(link) {
  const own = link && link.custom_text ? String(link.custom_text).trim() : '';
  if (own) return own;
  return (link && link.campaign && link.campaign.name) || (link && link.text) || '';
}

/// What the step stores: plain text exactly as typed, and each linked chip as its campaign token.
function cmBodyValue() {
  const el = cmBodyEl();
  if (!el) return '';
  let out = '';
  (function walk(node) {
    for (let i = 0; i < node.childNodes.length; i++) {
      const n = node.childNodes[i];
      if (n.nodeType === 3) { out += n.nodeValue; continue; }
      if (n.nodeType !== 1) continue;
      if (n.classList && n.classList.contains('cm-clink')) {
        out += '{{incentiveswift_campaign:' + n.getAttribute('data-link-id') + '}}';
      } else if (n.tagName === 'BR') {
        out += '\n';
      } else {
        if ((n.tagName === 'DIV' || n.tagName === 'P') && out && out.slice(-1) !== '\n') out += '\n';
        walk(n);
      }
    }
  })(el);
  return out;
}

async function cmEditStep(stepId) {
  const s = CM_STEPS[stepId] || {};
  const isSms = s.channel === 'sms';
  CM_EDIT = { stepId: stepId, links: [], status: null, rules: null, selected: null, savedRange: null };
  showModal('Edit step — ' + fh(s.template_name || ''),
    '<div style="display:flex;gap:16px;align-items:flex-start;flex-wrap:wrap">' +
      '<div style="flex:1 1 300px;min-width:0">' +
        '<div class="form-group"><label>Send as</label>' +
          '<select id="csChannel"><option value="email"' + (isSms ? '' : ' selected') + '>Email</option>' +
          '<option value="sms"' + (isSms ? ' selected' : '') + '>Text message (SMS)</option></select>' +
          '<div class="form-hint">A text sends the body to the contact\'s phone number; the subject is not used. A text carries the campaign name followed by its short link.</div></div>' +
        '<div class="form-group"><label>Purpose (one line, shown in the list)</label><input type="text" id="csPurpose" value="' + escapeHtml(s.purpose || '') + '"></div>' +
        '<div class="form-group"><label>Subject (email only)</label><input type="text" id="csSubject" value="' + escapeHtml(s.subject || '') + '"></div>' +
        '<div class="form-group"><label>Body — the email itself, or the text message</label>' +
          '<div style="display:flex;gap:8px;align-items:center;margin-bottom:6px;flex-wrap:wrap">' +
            '<div style="position:relative">' +
              '<button type="button" class="btn btn-secondary btn-sm" id="cmCampBtn" data-ops="cm-campaign-pick" aria-haspopup="true" onclick="cmCampToggle(event)">Add IncentiveSwift campaign ▾</button>' +
              '<div id="cmCampMenu" data-ops="cm-campaign-menu" style="display:none;position:absolute;z-index:40;top:100%;left:0;margin-top:4px;min-width:250px;max-height:320px;overflow:auto;background:var(--bg-card,#1b1f2a);border:1px solid var(--border-color,#2c3344);border-radius:8px;padding:6px;box-shadow:0 8px 24px rgba(0,0,0,.35)"></div>' +
            '</div>' +
          '</div>' +
          '<div id="csBody" contenteditable="true" role="textbox" aria-multiline="true" aria-label="Body — the email itself, or the text message" data-ops="cm-step-body" style="min-height:220px;width:100%;box-sizing:border-box;border:1px solid var(--border-color,#2c3344);border-radius:8px;padding:10px;white-space:pre-wrap;font-family:inherit;font-size:.9rem;line-height:1.5;outline:none"></div>' +
          '<div class="form-hint">Paste the copy here. {{first_name}} becomes the person\'s first name and {{demo_link}} becomes your booking link — both are filled in when the mail goes out. An empty body sends nothing: the sequence stops at that step instead of mailing a blank.</div></div>' +
        '<div class="form-group"><label>Delay (days)</label><input type="number" id="csDelay" value="' + (s.delay_days || 0) + '"></div>' +
      '</div>' +
      '<div id="cmLinkPanel" data-ops="cm-link-panel" aria-live="polite" style="display:none;flex:0 0 255px;min-width:220px;border:1px solid var(--border-color,#2c3344);border-radius:8px;padding:12px;box-sizing:border-box"></div>' +
    '</div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="cmSaveStep(\'' + stepId + '\')">Save</button>', true);
  cmBodyLoad(s.body || '');
  cmEditLoad();
}

async function cmEditLoad() {
  if (!CM_EDIT) return;
  try { CM_EDIT.status = await API.get('/incentiveswift/status'); }
  catch (e) { CM_EDIT.status = { connected: false, campaigns: [], live_error: e.message }; }
  try {
    const d = await API.get('/campaigns/steps/' + CM_EDIT.stepId + '/campaign-links');
    CM_EDIT.links = d.links || [];
  } catch (e) { CM_EDIT.links = []; }
  try { if (!CM_TAGS.length) CM_TAGS = famList(await API.get('/tags'), 'tags'); } catch (e2) {}
  // re-paint the body now the picked links (names, ended state) are known
  const el = cmBodyEl();
  if (el) {
    const body = cmBodyValue();
    cmBodyFill(el, body, CM_EDIT.links);
  }
  if (CM_EDIT.links.length) cmLinkSelect(CM_EDIT.links[0].id);
}

function cmCampToggle(ev) {
  if (ev) { ev.preventDefault(); ev.stopPropagation(); }
  const menu = document.getElementById('cmCampMenu');
  if (!menu || !CM_EDIT) return;
  const el = cmBodyEl();
  const sel = window.getSelection();
  if (el && sel && sel.rangeCount && el.contains(sel.getRangeAt(0).commonAncestorContainer)) {
    CM_EDIT.savedRange = sel.getRangeAt(0).cloneRange();
  }
  if (menu.style.display === 'block') { menu.style.display = 'none'; return; }
  menu.innerHTML = cmCampMenuHtml();
  menu.style.display = 'block';
}

function cmCampMenuHtml() {
  const st = (CM_EDIT && CM_EDIT.status) || {};
  let h = '<div style="padding:6px 8px;font-size:.76rem;color:var(--text-secondary,#9aa4b2);font-weight:600">IncentiveSwift campaigns</div>';
  if (!st.connected) {
    h += '<div style="padding:6px 8px;font-size:.82rem">Connect IncentiveSwift to pick one of your campaigns here.</div>' +
         '<button type="button" class="btn btn-primary btn-sm" style="margin:4px 6px 6px" data-ops="cm-campaign-connect" onclick="cmCampGoConnect()">Connect IncentiveSwift</button>';
    return h;
  }
  const list = st.campaigns || [];
  if (st.stale && st.cached_at) {
    h += '<div style="padding:4px 8px;font-size:.75rem;color:#f59e0b">IncentiveSwift is not answering right now — showing the list saved ' + fh(new Date(st.cached_at).toLocaleString()) + '.</div>';
  }
  if (!list.length) {
    h += '<div style="padding:6px 8px;font-size:.82rem">No active campaigns.</div>' +
         '<a class="btn btn-secondary btn-sm" style="margin:4px 6px 6px" href="https://app.incentiveswift.com" target="_blank" rel="noopener">Create one in IncentiveSwift</a>';
    return h;
  }
  if (list.length > 8) {
    h += '<input id="cmCampSearch" type="text" placeholder="Search campaigns" aria-label="Search campaigns" oninput="cmCampSearch(this.value)" style="width:calc(100% - 12px);margin:2px 6px 6px;padding:6px 8px;border-radius:6px;border:1px solid var(--border-color,#2c3344);background:transparent;color:inherit">';
  }
  h += '<div id="cmCampList">' + cmCampListHtml(list) + '</div>';
  return h;
}

function cmCampListHtml(list) {
  return list.map(function (c) {
    return '<button type="button" class="cm-camp-opt" data-campaign-id="' + escapeHtml(c.id) + '" onclick="cmCampPick(\'' + escapeHtml(c.id) + '\')" style="display:block;width:100%;text-align:left;padding:7px 8px;border:0;background:transparent;color:inherit;border-radius:6px;cursor:pointer;font-size:.85rem">' + fh(c.name) + '</button>';
  }).join('');
}

function cmCampSearch(q) {
  const st = (CM_EDIT && CM_EDIT.status) || {};
  const list = (st.campaigns || []).filter(function (c) {
    return !q || String(c.name || '').toLowerCase().indexOf(String(q).toLowerCase()) >= 0;
  });
  const box = document.getElementById('cmCampList');
  if (box) box.innerHTML = list.length ? cmCampListHtml(list) : '<div style="padding:6px 8px;font-size:.82rem">No campaign matches.</div>';
}

function cmCampGoConnect() {
  closeModal();
  switchTab('integrations');
  setTimeout(function () {
    const el = document.getElementById('icIncentiveWrap');
    if (el && el.scrollIntoView) el.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }, 300);
}

async function cmCampPick(campaignId) {
  if (!CM_EDIT) return;
  const menu = document.getElementById('cmCampMenu');
  if (menu) menu.style.display = 'none';
  try {
    const d = await API.post('/campaigns/steps/' + CM_EDIT.stepId + '/campaign-links', { campaign_id: campaignId });
    CM_EDIT.links.push(d);
    cmBodyInsert(d.id);
    cmLinkSelect(d.id);
    toast('Campaign added — save the step to keep it', 'success');
  } catch (e) {
    toast(e.message || 'Could not add the campaign', 'error');
  }
}

function cmBodyInsert(linkId) {
  const el = cmBodyEl();
  if (!el || !CM_EDIT) return;
  const link = (CM_EDIT.links || []).find(function (l) { return l.id === linkId; });
  const sp = cmLinkSpan(linkId, link);
  el.focus();
  let range = CM_EDIT.savedRange;
  if (!range || !el.contains(range.commonAncestorContainer)) {
    range = document.createRange();
    range.selectNodeContents(el);
    range.collapse(false);
  }
  range.deleteContents();
  range.insertNode(sp);
  const after = document.createRange();
  after.setStartAfter(sp);
  after.collapse(true);
  const sel = window.getSelection();
  if (sel) { sel.removeAllRanges(); sel.addRange(after); }
  CM_EDIT.savedRange = after.cloneRange();
}

function cmCurrentLink() {
  if (!CM_EDIT || !CM_EDIT.selected) return null;
  return CM_EDIT.links.find(function (l) { return l.id === CM_EDIT.selected; }) || null;
}

async function cmLinkSelect(linkId) {
  if (!CM_EDIT) return;
  CM_EDIT.selected = linkId;
  const link = CM_EDIT.links.find(function (l) { return l.id === linkId; });
  const panel = document.getElementById('cmLinkPanel');
  if (!panel) return;
  if (!link) { panel.style.display = 'none'; panel.innerHTML = ''; return; }
  if (!CM_EDIT.rules) {
    try { CM_EDIT.rules = (await API.get('/automation/rules')).rules || []; } catch (e) { CM_EDIT.rules = []; }
  }
  const box = link.link || {};
  const camp = link.campaign || {};
  const tagIds = box.tag_ids || [];
  const tagOpts = (CM_TAGS || []).slice(0, 500).map(function (t) {
    return '<option value="' + escapeHtml(t.id) + '"' + (tagIds.indexOf(t.id) >= 0 ? ' selected' : '') + '>' + fh(t.name) + '</option>';
  }).join('');
  const ruleOpts = '<option value="">None</option>' + (CM_EDIT.rules || []).map(function (r) {
    return '<option value="' + escapeHtml(r.id) + '"' + (box.automation_rule_id === r.id ? ' selected' : '') + '>' + fh(r.name) + '</option>';
  }).join('');
  const ended = camp.ended || (camp.status && camp.status !== 'active');
  panel.style.display = 'block';
  panel.innerHTML =
    '<div style="font-weight:600;font-size:.95rem">' + fh(camp.name || 'Campaign') + '</div>' +
    '<div class="form-hint" style="margin:2px 0 10px">Link filled in from IncentiveSwift</div>' +
    (ended ? '<div style="margin:0 0 10px;padding:8px;border-radius:6px;background:rgba(239,68,68,.15);font-size:.8rem">This campaign has ended. The message pauses instead of sending a dead link until the campaign is active again.</div>' : '') +
    '<div class="form-group"><label for="cmLinkText">Text shown in the email</label>' +
      '<input type="text" id="cmLinkText" value="' + escapeHtmlAttr(cmLinkWords(link)) + '" onchange="cmLinkSaveText()"></div>' +
    '<div class="form-group"><label for="cmLinkTag">When clicked, add tag</label>' +
      '<select id="cmLinkTag" multiple size="4" onchange="cmLinkSaveTags()">' + tagOpts + '</select>' +
      '<div class="form-hint">Pick one or more. The default is clicked-reward.</div></div>' +
    '<div class="form-group"><label for="cmLinkAuto">Then start automation</label>' +
      '<select id="cmLinkAuto" onchange="cmLinkSaveAuto()">' + ruleOpts + '</select></div>' +
    '<button type="button" class="btn btn-ghost btn-sm" data-ops="cm-link-remove" onclick="cmLinkRemove()">Remove campaign</button>';
}

async function cmLinkSaveText() {
  const link = cmCurrentLink();
  if (!link) return;
  const input = document.getElementById('cmLinkText');
  const val = input ? (input.value || '').trim() : '';
  try {
    const d = await API.patch('/campaigns/campaign-links/' + link.id, { custom_text: val });
    Object.assign(link, d);
    const sp = document.querySelector('#csBody .cm-clink[data-link-id="' + link.id + '"]');
    if (sp) sp.textContent = cmLinkWords(link);
    toast(val ? 'Link text saved' : 'Link text now follows the campaign name', 'success');
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

async function cmLinkSaveTags() {
  const link = cmCurrentLink();
  if (!link) return;
  const sel = document.getElementById('cmLinkTag');
  const ids = sel ? Array.prototype.slice.call(sel.options).filter(function (o) { return o.selected; }).map(function (o) { return o.value; }) : [];
  try {
    const d = await API.patch('/campaigns/campaign-links/' + link.id, { tag_ids: ids });
    Object.assign(link, d);
    toast('Click tag saved', 'success');
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

async function cmLinkSaveAuto() {
  const link = cmCurrentLink();
  if (!link) return;
  const sel = document.getElementById('cmLinkAuto');
  const val = sel ? (sel.value || '') : '';
  try {
    const d = await API.patch('/campaigns/campaign-links/' + link.id, { automation_rule_id: val || 'none' });
    Object.assign(link, d);
    toast(val ? 'Automation saved' : 'No automation on this link', 'success');
  } catch (e) { toast('Save failed: ' + e.message, 'error'); }
}

async function cmLinkRemove() {
  const link = cmCurrentLink();
  if (!link || !CM_EDIT) return;
  try {
    await API.del('/campaigns/campaign-links/' + link.id);
    const sp = document.querySelector('#csBody .cm-clink[data-link-id="' + link.id + '"]');
    if (sp && sp.parentNode) sp.parentNode.replaceChild(document.createTextNode(sp.textContent || ''), sp);
    CM_EDIT.links = CM_EDIT.links.filter(function (l) { return l.id !== link.id; });
    CM_EDIT.selected = null;
    const panel = document.getElementById('cmLinkPanel');
    if (panel) { panel.style.display = 'none'; panel.innerHTML = ''; }
    toast('Campaign removed from this step', 'success');
  } catch (e) { toast('Remove failed: ' + e.message, 'error'); }
}

async function cmSaveStep(stepId) {
  try {
    // Empty strings are sent as they are, never folded into null: the server's UPDATE uses COALESCE,
    // so a null would KEEP the old value and a writer could add a subject but never clear one.
    const bodyEl = document.getElementById('csBody');
    const body = bodyEl ? cmBodyValue() : '';
    await API.patch('/campaigns/steps/' + stepId, {
      channel: document.getElementById('csChannel').value,
      purpose: (document.getElementById('csPurpose').value || '').trim(),
      subject: (document.getElementById('csSubject').value || '').trim(),
      body: body,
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