/* CoreSwift console module: consents
 *
 * The screen for the shared consent / suppression / identity layer (kanban t_fae4f6a9). It calls
 * the account's own named routes under /api/consent/** — the same routes an API key reaches — so
 * what an operator sees here is decided by the same tenant scope and role gate as the API and
 * the MCP door.
 *
 * Three things the panel refuses to fake:
 *   * It never says "allowed" from a cached row: every answer is a fresh decision from the
 *     consent service, with its code and reason shown as the service wrote them.
 *   * It has no send button. An allowed contact check is permission to send, not a send.
 *   * A refusal is shown as a sentence, not a red X, and the status code is not printed.
 */

window.CON = { person: null, lastCheck: null };

TAB_RENDERERS['consents'] = function () {
  return pageHeader(
    'Consents',
    'Who may be contacted, on which channel, for what purpose — and what this account has recorded',
    '<button class="btn btn-secondary btn-sm" data-ops="con-reload" onclick="conInit()">↻ Reload</button>'
  ) + '<div id="conWrap"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>';
};
TAB_LOADERS['consents'] = async function () { await conInit(); };

function conEsc(v) { return escapeHtml(v == null ? '' : String(v)); }

function conId(prefix) {
  try {
    if (window.crypto && crypto.randomUUID) return prefix + ':' + crypto.randomUUID();
  } catch (_) {}
  return prefix + ':' + Date.now() + ':' + Math.random().toString(36).slice(2, 10);
}

function conInit() {
  var wrap = document.getElementById('conWrap');
  if (!wrap) return;
  wrap.innerHTML =
    /* ---- Consent-layer connection (this account's own credential) ------------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Consent-layer connection</h3>' +
      '<p class="form-hint">Guide: your account has its own key to the consent service. Connect it once with the account\'s admin credential from the consent service (it starts with cl_) — CoreSwift checks it, seals it and issues your account\'s working key; neither key is ever shown again. See the guide: Consents → Connecting your account.</p>' +
      '<div id="conConnState"><div class="form-hint">Loading the connection state…</div></div>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-top:8px">' +
        '<input id="conConnAdmin" type="password" class="form-input" style="flex:1 1 260px" placeholder="Account consent-layer admin credential (cl_...)" autocomplete="off" />' +
        '<input id="conConnLabel" class="form-input" style="flex:0 1 200px" placeholder="Label (optional)" />' +
        '<button class="btn btn-primary" id="conConnSetBtn" onclick="conConnSet()">Connect</button>' +
      '</div>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-top:8px">' +
        '<button class="btn btn-secondary btn-sm" id="conConnRotateBtn" onclick="conConnRotate()">Rotate working credential</button>' +
        '<button class="btn btn-secondary btn-sm" id="conConnDiscBtn" onclick="conConnDisconnect()">Disconnect</button>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Guide: Rotate replaces the working credential and retires the old one at the service; Disconnect retires it and clears the stored keys, so nothing is checked or changed for this account until it is connected again.</p>' +
      '<div id="conConnOut" style="margin-top:12px"></div>' +
    '</div></div>' +

    /* ---- Consent wording on your public forms (kanban t_7832c786) ------------------- */
    '<div class="card" style="margin-bottom:16px" data-con-card="wording"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Consent wording on your public forms</h3>' +
      '<p class="form-hint">Guide: this is the exact sentence a person agrees to on your public newsletter page and on your lead form. Edit it here once and both forms show the new sentence — a changed word is a new version, and every answer from the forms records the sentence and version the person saw. See the guide: Consents → The wording on your public forms.</p>' +
      '<div id="conWordingBox"><div class="form-hint">Loading the consent wording…</div></div>' +
      '<div id="conWordingOut" style="margin-top:8px"></div>' +
      '<p class="form-hint" style="margin:10px 0 0">Guide: a ticked box grants that purpose for the address, and a box left empty records nothing at all. Answers reach the consent service straight away; when it cannot be reached the answer waits in the list below and is sent automatically later. Nothing is ever shown as given unless the consent service accepted it.</p>' +
      '<details style="margin-top:10px" data-con-details="captures"><summary><strong>Recent answers from your public forms</strong></summary>' +
        '<p class="form-hint">Guide: each answer shows the purpose, whether it was a yes or a no, the wording version the person saw, the evidence reference and whether the consent service accepted it (Sent) or it is still waiting (Queued, with the reason).</p>' +
        '<div id="conCapturesBox"><div class="form-hint">Loading recent answers…</div></div>' +
      '</details>' +
    '</div></div>' +

    /* ---- Find a person -------------------------------------------------------------- */
    /* ---- Find a person -------------------------------------------------------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Find a person</h3>' +
      '<p class="form-hint">Guide: search by email, phone, name or business. Results show masked addresses — this screen never lists full contact details.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input id="conQuery" class="form-input" style="flex:1 1 260px" placeholder="Email, phone, name or business" />' +
        '<select id="conQueryKind" class="form-input" style="max-width:160px">' +
          '<option value="auto">Detect type</option><option value="identifier">Email / phone</option>' +
          '<option value="name">Name</option><option value="business">Business</option>' +
        '</select>' +
        '<button class="btn btn-primary" id="conSearchBtn" onclick="conSearch()">Search</button>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Guide: a person with no permission on file is not a refusal to look — it means nothing has been recorded for them yet.</p>' +
      '<div id="conResults" style="margin-top:12px"></div>' +
    '</div></div>' +

    /* ---- Person detail -------------------------------------------------------------- */
    '<div class="card" id="conPersonCard" style="margin-bottom:16px;display:none"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Permission and history</h3>' +
      '<p class="form-hint">Guide: this is what the service answers for this person right now — a permission grid for every address, channel and purpose (Allowed or Denied in words, with the wording version and the date from the record), the active suppressions above it, each naming the event behind it, and the history below with its source. Events are never edited: a correction is recorded as a new event.</p>' +
      '<div id="conPerson"></div>' +
    '</div></div>' +

    /* ---- Test a contact ------------------------------------------------------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Test a contact</h3>' +
      '<p class="form-hint">Guide: ask whether this account may contact one address or number, on one channel, for one purpose, right now. Nothing is sent — this only asks for the answer.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input id="conCheckValue" class="form-input" style="flex:1 1 220px" placeholder="Email address or phone number" />' +
        '<select id="conCheckChannel" class="form-input" style="max-width:130px"><option value="email">Email</option><option value="sms">Text message</option></select>' +
        '<select id="conCheckPurpose" class="form-input" style="max-width:170px"><option value="marketing">Marketing</option><option value="newsletter">Newsletter</option><option value="prospecting">Prospecting</option><option value="service">Service update</option><option value="transactional">Transactional</option><option value="booking">Booking</option><option value="support">Support</option><option value="contest_loyalty">Contest or loyalty</option></select>' +
        '<button class="btn btn-primary" id="conCheckBtn" onclick="conCheck()">Check permission</button>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Guide: an allowed answer is only good for a short while — check again before a later send. A denied answer is final for that channel and purpose.</p>' +
      '<div id="conCheckOut" style="margin-top:12px"></div>' +
    '</div></div>' +

    /* ---- Record an opt-out ---------------------------------------------------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Record an opt-out or correction</h3>' +
      '<p class="form-hint">Guide: record what a person asked for — an opt-out stops contact on that channel and purpose immediately. Use "all purposes" when they asked you to stop contacting them at all.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input id="conOptValue" class="form-input" style="flex:1 1 220px" placeholder="Email address or phone number" />' +
        '<select id="conOptChannel" class="form-input" style="max-width:130px"><option value="email">Email</option><option value="sms">Text message</option></select>' +
        '<select id="conOptPurpose" class="form-input" style="max-width:170px"><option value="marketing">Marketing</option><option value="service">Service update</option><option value="transactional">Transactional</option><option value="">All purposes</option></select>' +
        '<select id="conOptReason" class="form-input" style="max-width:190px"><option value="opt_out">Asked us to stop</option><option value="revocation">Withdrew permission</option><option value="do_not_contact">Do not contact</option><option value="complaint">Complaint</option><option value="manual">Recorded by an operator</option></select>' +
        '<button class="btn btn-primary" id="conOptBtn" onclick="conRecordOptOut()">Record opt-out</button>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Guide: an opt-out also blocks any older permission for the same channel and purpose, so you do not need to remove that separately.</p>' +
      '<div id="conOptOut" style="margin-top:12px"></div>' +
    '</div></div>' +

    /* ---- Lift a suppression (administrators only) ----------------------------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">Lift a suppression (administrators only)</h3>' +
      '<p class="form-hint">Guide: only lift a suppression when it was recorded in error or the person asked to be contacted again. Every lift is recorded with who did it and why.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
        '<input id="conLiftValue" class="form-input" style="flex:1 1 220px" placeholder="Email address or phone number" />' +
        '<select id="conLiftChannel" class="form-input" style="max-width:130px"><option value="email">Email</option><option value="sms">Text message</option></select>' +
        '<select id="conLiftPurpose" class="form-input" style="max-width:170px"><option value="marketing">Marketing</option><option value="service">Service update</option><option value="transactional">Transactional</option><option value="">All purposes</option></select>' +
        '<select id="conLiftKind" class="form-input" style="max-width:210px"><option value="recorded_in_error">It was recorded in error</option><option value="person_reopted_in">The person opted back in</option></select>' +
        '<button class="btn btn-secondary" id="conLiftBtn" onclick="conLift()">Lift suppression</button>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Guide: if the person opted back in, record their new permission as well — a lift alone does not create new permission.</p>' +
      '<div id="conLiftOut" style="margin-top:12px"></div>' +
    '</div></div>' +

    /* ---- More identity actions: one control per remaining consent operation ------------- */
    '<div class="card" style="margin-bottom:16px"><div class="card-body">' +
      '<h3 style="margin:0 0 4px">More identity actions</h3>' +
      '<p class="form-hint">Guide: these are the remaining consent actions — resolve or link a person, queue and settle an identity match, merge or split, import a list, export, hold or erase, and look up a past check. Each one runs the same recorded action the API and MCP door run.</p>' +
      '<details style="margin-top:8px"><summary><strong>Resolve / link / engagement</strong></summary>' +
        '<p class="form-hint">Guide: resolve finds or creates the person for an email or phone; link attaches another address to that person; an engagement (reply, booking, purchase or opt-in tied to a permission) is what makes a record warm.</p>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conResolveValue" class="form-input" style="flex:1 1 200px" placeholder="Email or phone" />' +
          '<input id="conResolveName" class="form-input" style="flex:1 1 160px" placeholder="Display name (optional)" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conResolve()">Resolve identity</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conLinkId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conLinkValue" class="form-input" style="flex:1 1 200px" placeholder="Email or phone to link" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conLink()">Link identifier</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conUnlinkId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conUnlinkIdent" class="form-input" style="flex:1 1 200px" placeholder="Identifier id" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conUnlink()">Unlink identifier</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conEngId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conEngPerm" class="form-input" style="flex:1 1 200px" placeholder="Permission event id" />' +
          '<select id="conEngKind" class="form-input" style="max-width:170px"><option value="form_submission">Form submission</option><option value="reply">Reply</option><option value="booking">Booking</option><option value="purchase">Purchase</option></select>' +
          '<button class="btn btn-secondary btn-sm" onclick="conEngagement()">Record engagement</button>' +
        '</div>' +
        '<div id="conMoreOut1"></div>' +
      '</details>' +

      '<details style="margin-top:8px"><summary><strong>Identity matches, merge and split</strong></summary>' +
        '<p class="form-hint">Guide: a match review queues two records that look like one person — nothing merges until an administrator confirms. Merge keeps one record and folds the other in; split moves addresses back out (or undoes a merge).</p>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conRevLeft" class="form-input" style="flex:1 1 180px" placeholder="Left identity id" />' +
          '<input id="conRevRight" class="form-input" style="flex:1 1 180px" placeholder="Right identity id" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conRequestReview()">Queue match review</button>' +
        '</div>' +
        '<button class="btn btn-secondary btn-sm" onclick="conLoadReviews()">Show open match reviews</button>' +
        '<div id="conReviews" style="margin-top:8px"></div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conMergeKeep" class="form-input" style="flex:1 1 180px" placeholder="Keep identity id" />' +
          '<input id="conMergeAbsorb" class="form-input" style="flex:1 1 180px" placeholder="Absorb identity id" />' +
          '<input id="conMergeNote" class="form-input" style="flex:1 1 180px" placeholder="Why (required)" />' +
          '<label class="form-hint"><input type="checkbox" id="conMergeConfirmed" /> I confirmed these are the same person</label>' +
          '<button class="btn btn-secondary btn-sm" onclick="conMerge()">Merge identities</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conSplitId" class="form-input" style="flex:1 1 180px" placeholder="Identity id" />' +
          '<input id="conSplitIdents" class="form-input" style="flex:1 1 200px" placeholder="Identifier ids, comma separated" />' +
          '<input id="conSplitNote" class="form-input" style="flex:1 1 160px" placeholder="Why (required)" />' +
          '<label class="form-hint"><input type="checkbox" id="conSplitConfirmed" /> Confirmed</label>' +
          '<button class="btn btn-secondary btn-sm" onclick="conSplit()">Split identity</button>' +
        '</div>' +
        '<div id="conMoreOut2"></div>' +
      '</details>' +

      '<details style="margin-top:8px"><summary><strong>Import, export, legal hold, erasure, batch check, decision lookup</strong></summary>' +
        '<p class="form-hint">Guide: import a small list of addresses (it can carry opt-outs — dry run first, then commit); export one person for a data request; a legal hold freezes erasure until released; an erasure needs a request and a SECOND administrator to approve; batch check asks for several answers at once; decision lookup shows a past answer.</p>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conImportEmails" class="form-input" style="flex:1 1 260px" placeholder="Emails to import, comma separated" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conImport(true)">Import dry run</button>' +
          '<button class="btn btn-secondary btn-sm" onclick="conImport(false)">Import as opt-outs</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conExportId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conExportNote" class="form-input" style="flex:1 1 220px" placeholder="Reason for the export" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conExport()">Export identity</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conHoldId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conHoldNote" class="form-input" style="flex:1 1 200px" placeholder="Hold reason" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conHold()">Place legal hold</button>' +
          '<input id="conReleaseId" class="form-input" style="flex:1 1 200px" placeholder="Legal hold id" />' +
          '<input id="conReleaseNote" class="form-input" style="flex:1 1 180px" placeholder="Release note" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conRelease()">Release hold</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conEraseId" class="form-input" style="flex:1 1 200px" placeholder="Identity id" />' +
          '<input id="conEraseNote" class="form-input" style="flex:1 1 200px" placeholder="Reason" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conEraseRequest()">Request erasure</button>' +
          '<input id="conApproveId" class="form-input" style="flex:1 1 200px" placeholder="Erasure request id" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conEraseApprove()">Approve erasure (a second administrator)</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conBatchEmails" class="form-input" style="flex:1 1 240px" placeholder="Emails to check, comma separated" />' +
          '<select id="conBatchChannel" class="form-input" style="max-width:130px"><option value="email">Email</option><option value="sms">Text message</option></select>' +
          '<select id="conBatchPurpose" class="form-input" style="max-width:170px"><option value="marketing">Marketing</option><option value="service">Service update</option></select>' +
          '<button class="btn btn-secondary btn-sm" onclick="conBatchCheck()">Check these contacts</button>' +
        '</div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap;margin:8px 0">' +
          '<input id="conDecisionId" class="form-input" style="flex:1 1 240px" placeholder="Decision id" />' +
          '<button class="btn btn-secondary btn-sm" onclick="conDecision()">Look up decision</button>' +
        '</div>' +
        '<div id="conMoreOut3"></div>' +
      '</details>' +
    '</div></div>';
  conConnLoad();
  conWordingLoad();
  conCapturesLoad();
}

/* ---- CONSULT THE ACCOUNT'S OWN CONSENT WORDING (kanban t_7832c786) -------------------------
 * Two sentences, one row each: the newsletter sentence (shown on the public newsletter page and as
 * the newsletter box on the lead form) and the marketing sentence (the marketing box). Saving a
 * changed word makes a NEW version; saving the same sentence changes nothing. A read_only key can
 * read both; only an account administrator can change either.
 */
async function conWordingLoad() {
  var box = document.getElementById('conWordingBox');
  if (!box) return;
  try {
    var r = await API.get('/consent/wording');
    if (!document.getElementById('conWordingBox')) return;
    box.innerHTML = conWordingHtml(r);
  } catch (e) {
    box.innerHTML = conErr(e);
  }
}

function conWordingHtml(r) {
  var items = (r && r.purposes) || [];
  if (!items.length) {
    return '<p class="form-hint">No consent wording is stored for this account yet.</p>';
  }
  return items.map(function (w) {
    var id = 'conW_' + conEsc(w.purpose);
    return '<div data-con-wording="' + conEsc(w.purpose) + '" data-wording-version="' + conEsc(w.version) + '" style="margin:10px 0">' +
      '<label for="' + id + '" style="display:block;font-weight:600;font-size:13px;margin-bottom:4px">' +
        conEsc(w.label) +
        ' <span class="badge" data-con-version="' + conEsc(w.version) + '">version ' + conEsc(w.version) + '</span>' +
        (w.is_default ? ' <span class="form-hint">starting sentence — edit it to make it yours</span>' : '') +
        (w.updated_at ? ' <span class="form-hint">updated ' + conEsc(conWhen(w.updated_at)) + '</span>' : '') +
      '</label>' +
      '<textarea id="' + id + '" class="form-input" rows="2" maxlength="600" style="width:100%">' + conEsc(w.text) + '</textarea>' +
      '<div style="margin-top:6px"><button class="btn btn-secondary btn-sm" data-con-save="' + conEsc(w.purpose) + '" onclick="conWordingSave(\'' + conEsc(w.purpose) + '\')">Save ' + conEsc(w.label) + ' sentence</button></div>' +
    '</div>';
  }).join('');
}

async function conWordingSave(purpose) {
  var el = document.getElementById('conW_' + purpose);
  var out = document.getElementById('conWordingOut');
  if (!el || !out) return;
  var text = (el.value || '').trim();
  if (!text) {
    out.innerHTML = '<p class="form-hint">Write the sentence a person agrees to before saving it.</p>';
    return;
  }
  out.innerHTML = '<p class="form-hint">Saving…</p>';
  try {
    var r = await API.put('/consent/wording', { purpose: purpose, text: text });
    var v = (r && r.wording && r.wording.version) || '';
    out.innerHTML = '<p class="form-hint" data-con-wording-out="' + conEsc(purpose) + '">' + (r && r.changed
      ? 'Saved. Your public forms now show this sentence as version ' + conEsc(v) + '.'
      : 'Nothing changed — that is the sentence your forms already show (version ' + conEsc(v) + ').') + '</p>';
    conWordingLoad();
  } catch (e) {
    out.innerHTML = conErr(e);
  }
}

async function conCapturesLoad() {
  var box = document.getElementById('conCapturesBox');
  if (!box) return;
  try {
    var r = await API.get('/consent/captures');
    if (!document.getElementById('conCapturesBox')) return;
    box.innerHTML = conCapturesHtml(r);
  } catch (e) {
    box.innerHTML = conErr(e);
  }
}

function conCapturesHtml(r) {
  var rows = (r && r.captures) || [];
  if (!rows.length) {
    return '<p class="form-hint">No answers from your public forms yet. Each one will appear here the moment a person submits the form.</p>';
  }
  var outcomeWord = { granted: 'Yes — granted', denied: 'No — denied' };
  var syncWord = { sent: 'Sent to the consent service', queued: 'Queued — waiting to be sent', refused: 'Refused by the consent service' };
  return '<div style="overflow-x:auto"><table class="table" style="width:100%;border-collapse:collapse" data-con-table="captures"><thead><tr>' +
    '<th style="text-align:left">When</th><th style="text-align:left">Form</th><th style="text-align:left">Purpose</th>' +
    '<th style="text-align:left">Answer</th><th style="text-align:left">Wording version</th><th style="text-align:left">Address</th>' +
    '<th style="text-align:left">Delivery</th></tr></thead><tbody>' +
    rows.map(function (c) {
      return '<tr data-capture="' + conEsc(c.id) + '" data-capture-sync="' + conEsc(c.sync_state) + '" data-capture-outcome="' + conEsc(c.outcome) + '">' +
        '<td>' + conEsc(conWhen(c.captured_at)) + '</td>' +
        '<td>' + conEsc(c.form_id_label || c.form_key) + '</td>' +
        '<td>' + conEsc(c.purpose_label || c.purpose) + '</td>' +
        '<td>' + conEsc(outcomeWord[c.outcome] || c.outcome) + '</td>' +
        '<td>' + conEsc(c.wording_version) + '</td>' +
        '<td>' + conEsc(c.address_masked) + '</td>' +
        '<td>' + conEsc(syncWord[c.sync_state] || c.sync_state) +
          (c.last_error ? '<br><span class="form-hint">' + conEsc(c.last_error) + '</span>' : '') +
          '<br><span class="form-hint">Evidence ' + conEsc(c.evidence_reference) + '</span></td></tr>';
    }).join('') + '</tbody></table></div>';
}

async function conConnLoad() {
  var box = document.getElementById('conConnState');
  if (!box) return;
  try {
    var st = await API.get('/consent/connection');
    box.innerHTML = conConnHtml(st);
  } catch (e) {
    box.innerHTML = conErr(e);
  }
}

function conConnHtml(st) {
  st = st || {};
  var state;
  if (st.connected) {
    state = '<div class="alert alert-success" role="status"><strong>Connected.</strong> This account has its own consent-layer credential' +
      (st.label ? ' (' + conEsc(st.label) + ')' : '') +
      (st.rotated_at ? ' — last issued or rotated ' + conEsc(String(st.rotated_at).slice(0, 10)) : '') + '.</div>';
  } else if (st.server_canary) {
    state = '<div class="alert alert-warning" role="status"><strong>Not connected individually.</strong> This account is using the server\'s shared canary credential for now. Connect it above so it has its own.</div>';
  } else if (st.status === 'revoked') {
    state = '<div class="alert alert-warning" role="status"><strong>Disconnected.</strong> Nothing is checked or changed for this account on the consent layer until it is connected again.</div>';
  } else {
    state = '<div class="alert alert-warning" role="status"><strong>Not connected.</strong> The consent layer is not switched on for this account yet — every consent check answers that plainly and changes nothing.</div>';
  }
  if (st.service_configured === false) {
    state += '<div class="form-hint" style="margin-top:4px">The consent service address is not set on this server, so a credential cannot be connected here yet — an operator sets it.</div>';
  }
  return state;
}

async function conConnSet() {
  var out = document.getElementById('conConnOut');
  var tokenEl = document.getElementById('conConnAdmin');
  var labelEl = document.getElementById('conConnLabel');
  if (!out || !tokenEl) return;
  var tok = (tokenEl.value || '').trim();
  if (!tok) { out.innerHTML = conErr(new Error('Paste the account\'s consent-layer admin credential first.')); return; }
  var body = { admin_credential: tok };
  var lab = ((labelEl && labelEl.value) || '').trim();
  if (lab) body.label = lab;
  out.innerHTML = '<div class="form-hint">Checking the credential with the consent layer and issuing this account\'s working credential…</div>';
  try {
    var st = await API.put('/consent/connection', body);
    tokenEl.value = '';
    out.innerHTML = '<div class="alert alert-success" role="status">The credential was accepted and sealed. This account is connected.</div>';
    var box = document.getElementById('conConnState');
    if (box) box.innerHTML = conConnHtml(st);
  } catch (e) { out.innerHTML = conErr(e); }
}

async function conConnRotate() {
  var out = document.getElementById('conConnOut');
  if (!out) return;
  out.innerHTML = '<div class="form-hint">Issuing a new working credential and retiring the old one…</div>';
  try {
    var st = await API.post('/consent/connection/rotate', {});
    out.innerHTML = '<div class="alert alert-success" role="status">The working credential was rotated. The old one no longer works.</div>';
    var box = document.getElementById('conConnState');
    if (box) box.innerHTML = conConnHtml(st);
  } catch (e) { out.innerHTML = conErr(e); }
}

async function conConnDisconnect() {
  var out = document.getElementById('conConnOut');
  if (!out) return;
  if (!confirm('Disconnect this account from the consent layer? Nothing is checked or changed for this account until it is connected again.')) return;
  out.innerHTML = '<div class="form-hint">Disconnecting…</div>';
  try {
    var st = await API.del('/consent/connection');
    out.innerHTML = '<div class="alert alert-success" role="status">This account is disconnected. Connect it again with its admin credential when you are ready.</div>';
    var box = document.getElementById('conConnState');
    if (box) box.innerHTML = conConnHtml(st);
  } catch (e) { out.innerHTML = conErr(e); }
}

function conOut(id, html) {
  var el = document.getElementById(id);
  if (el) el.innerHTML = html;
}

function conSplitList(v) {
  return (v || '').split(',').map(function (x) { return x.trim(); }).filter(Boolean);
}

async function conResolve() {
  try {
    var subject = conSubject(document.getElementById('conResolveValue').value);
    var body = { identifiers: [subject], source_record_id: 'coreswift-console', create_if_missing: true };
    var nm = (document.getElementById('conResolveName').value || '').trim();
    if (nm) body.display_name = nm;
    var r = await API.post('/consent/identities/resolve', body);
    conOut('conMoreOut1', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Identity ' + conEsc(r.identity_id || '') + ' — ' + conEsc(r.outcome || '') + '</div>');
  } catch (e) { conOut('conMoreOut1', conErr(e)); }
}

async function conLink() {
  try {
    var id = (document.getElementById('conLinkId').value || '').trim();
    var ident = conSubject(document.getElementById('conLinkValue').value);
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/identifiers', { identifier: ident, source_record_id: 'coreswift-console' });
    conOut('conMoreOut1', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">' + conEsc(JSON.stringify(r)) + '</div>');
  } catch (e) { conOut('conMoreOut1', conErr(e)); }
}

async function conUnlink() {
  try {
    var id = (document.getElementById('conUnlinkId').value || '').trim();
    var iid = (document.getElementById('conUnlinkIdent').value || '').trim();
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/identifiers/' + encodeURIComponent(iid) + '/unlink', { note: 'unlinked from the Consents screen' });
    conOut('conMoreOut1', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Identifier unlinked.</div>');
  } catch (e) { conOut('conMoreOut1', conErr(e)); }
}

async function conEngagement() {
  try {
    var id = (document.getElementById('conEngId').value || '').trim();
    var perm = (document.getElementById('conEngPerm').value || '').trim();
    var kind = document.getElementById('conEngKind').value;
    var eng = { kind: kind, source_system: 'coreswift', source_record_id: 'coreswift-console', occurred_at: new Date().toISOString(), actor: { kind: 'operator', reference: 'coreswift-console' }, idempotency_key: conId('coreswift:console-eng') };
    if (perm) eng.permission_event_id = perm;
    var r = await API.post('/consent/events/engagement', { subject: { identity_id: id }, engagement: eng });
    conOut('conMoreOut1', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Engagement recorded. Qualifies: ' + (r && r.qualifies ? 'yes' : 'no') + '</div>');
  } catch (e) { conOut('conMoreOut1', conErr(e)); }
}

async function conRequestReview() {
  try {
    var l = (document.getElementById('conRevLeft').value || '').trim();
    var r = (document.getElementById('conRevRight').value || '').trim();
    var out = await API.post('/consent/match-reviews', { left_id: l, right_id: r, note: 'queued from the Consents screen' });
    conOut('conReviews', '<p class="form-hint">Review queued: ' + conEsc(out && out.review_id) + '</p>');
  } catch (e) { conOut('conReviews', conErr(e)); }
}

async function conLoadReviews() {
  try {
    var rows = await API.get('/consent/match-reviews');
    if (!Array.isArray(rows) || !rows.length) { conOut('conReviews', '<p class="form-hint">No open match reviews.</p>'); return; }
    conOut('conReviews', rows.map(function (r) {
      return '<div class="form-hint" style="margin:4px 0">Review ' + conEsc(r.id) + ' — ' + conEsc((r.left && r.left.display_name) || 'unnamed') + ' / ' + conEsc((r.right && r.right.display_name) || 'unnamed') +
        ' <button class="btn btn-secondary btn-sm" onclick="conDismissReview(\'' + conEsc(r.id) + '\')">Dismiss</button></div>';
    }).join(''));
  } catch (e) { conOut('conReviews', conErr(e)); }
}

async function conDismissReview(id) {
  try {
    await API.post('/consent/match-reviews/' + encodeURIComponent(id) + '/dismiss', { note: 'dismissed on the Consents screen' });
    await conLoadReviews();
  } catch (e) { conOut('conReviews', conErr(e)); }
}

async function conMerge() {
  try {
    var body = {
      kept_id: (document.getElementById('conMergeKeep').value || '').trim(),
      absorbed_id: (document.getElementById('conMergeAbsorb').value || '').trim(),
      note: (document.getElementById('conMergeNote').value || '').trim(),
      confirmed: !!document.getElementById('conMergeConfirmed').checked
    };
    var r = await API.post('/consent/identities/merge', body);
    conOut('conMoreOut2', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Merged; kept ' + conEsc(r && r.kept_id) + '</div>');
  } catch (e) { conOut('conMoreOut2', conErr(e)); }
}

async function conSplit() {
  try {
    var id = (document.getElementById('conSplitId').value || '').trim();
    var body = {
      plan: { identifiers: conSplitList(document.getElementById('conSplitIdents').value) },
      note: (document.getElementById('conSplitNote').value || '').trim(),
      confirmed: !!document.getElementById('conSplitConfirmed').checked
    };
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/split', body);
    conOut('conMoreOut2', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Split recorded.</div>');
  } catch (e) { conOut('conMoreOut2', conErr(e)); }
}

async function conImport(dry) {
  try {
    var emails = conSplitList(document.getElementById('conImportEmails').value);
    if (!emails.length) throw new Error('Enter at least one email address.');
    var rows = emails.map(function (e, i) {
      var row = { source_record_id: 'coreswift-console-' + i, identifiers: [{ kind: 'email', value: e }], collected_at: new Date().toISOString() };
      if (!dry) row.opt_out = { channel: 'email', purpose: 'marketing' };
      return row;
    });
    var r = await API.post('/consent/imports', { source_system: 'coreswift', dry_run: !!dry, idempotency_key: conId('coreswift:console-import'), rows: rows });
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Import ' + (dry ? 'dry run' : 'committed') + ' — batch ' + conEsc(r && r.batch_id) + '</div>' +
      '<p class="form-hint">' + conEsc(JSON.stringify((r && r.counts) || {})) + '</p>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conExport() {
  try {
    var id = (document.getElementById('conExportId').value || '').trim();
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/export', { note: (document.getElementById('conExportNote').value || 'exported from the Consents screen').trim() });
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Export ready (' + conEsc(Object.keys(r || {}).length) + ' fields).</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conHold() {
  try {
    var id = (document.getElementById('conHoldId').value || '').trim();
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/legal-holds', { note: (document.getElementById('conHoldNote').value || 'hold placed from the Consents screen').trim() });
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Legal hold placed: ' + conEsc(r && r.hold_id) + '</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conRelease() {
  try {
    var id = (document.getElementById('conReleaseId').value || '').trim();
    await API.post('/consent/legal-holds/' + encodeURIComponent(id) + '/release', { note: (document.getElementById('conReleaseNote').value || 'released from the Consents screen').trim() });
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Legal hold released.</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conEraseRequest() {
  try {
    var id = (document.getElementById('conEraseId').value || '').trim();
    var r = await API.post('/consent/identities/' + encodeURIComponent(id) + '/erasure-requests', { note: (document.getElementById('conEraseNote').value || 'erasure requested from the Consents screen').trim() });
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Erasure requested: ' + conEsc(r && r.request_id) + ' — a second administrator must approve it.</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conEraseApprove() {
  try {
    var id = (document.getElementById('conApproveId').value || '').trim();
    await API.post('/consent/erasure-requests/' + encodeURIComponent(id) + '/approve', {});
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">Erasure approved and completed.</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conBatchCheck() {
  try {
    var emails = conSplitList(document.getElementById('conBatchEmails').value);
    if (!emails.length) throw new Error('Enter at least one email address.');
    var channel = document.getElementById('conBatchChannel').value;
    var purpose = document.getElementById('conBatchPurpose').value;
    var body = emails.map(function (e) { return { subject: { identifier: { kind: 'email', value: e } }, channel: channel, purpose: purpose }; });
    var rows = await API.post('/consent/checks/batch', body);
    conOut('conMoreOut3', (Array.isArray(rows) ? rows : []).map(function (d) {
      return '<div class="form-hint">' + conEsc(d.allowed ? 'Allowed' : 'Denied') + ' — ' + conEsc(d.code || '') + ' (' + conEsc(d.decision_id || '') + ')</div>';
    }).join(''));
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}

async function conDecision() {
  try {
    var id = (document.getElementById('conDecisionId').value || '').trim();
    var d = await API.get('/consent/checks/' + encodeURIComponent(id));
    conOut('conMoreOut3', '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px">' + conEsc(JSON.stringify(d && d.decision ? d.decision : d)) + '</div>');
  } catch (e) { conOut('conMoreOut3', conErr(e)); }
}


function conSubject(value) {
  var v = (value || '').trim();
  if (!v) throw new Error('Enter an email address or phone number first.');
  var kind = v.indexOf('@') >= 0 ? 'email' : 'phone';
  return { kind: kind, value: v };
}

function conErr(e) {
  return '<div class="alert alert-error" role="alert">' + conEsc(e && e.message ? e.message : 'The request failed.') + '</div>';
}

async function conSearch() {
  var out = document.getElementById('conResults');
  if (!out) return;
  var q = (document.getElementById('conQuery').value || '').trim();
  var kind = document.getElementById('conQueryKind').value;
  if (!q) { out.innerHTML = conErr(new Error('Type something to search for.')); return; }
  var body;
  if (kind === 'auto') kind = q.indexOf('@') >= 0 || /^[+0-9 ()\-]{7,}$/.test(q) ? 'identifier' : 'name';
  if (kind === 'identifier') body = { identifier: conSubject(q) };
  else if (kind === 'name') body = { name: q };
  else body = { business: q };
  out.innerHTML = '<div class="form-hint">Searching…</div>';
  try {
    var rows = await API.post('/consent/identities/search', body);
    if (!Array.isArray(rows) || !rows.length) {
      out.innerHTML = '<div class="form-hint">No person on file matches that yet. They appear here after a permission, opt-out or contact check is recorded for them.</div>';
      return;
    }
    out.innerHTML = rows.map(function (r) {
      var ids = (r.identifiers || []).map(function (i) { return conEsc(conMaskIdent(i)); }).join(' · ');
      return '<div class="card" style="margin-bottom:8px"><div class="card-body" style="padding:10px 12px">' +
        '<div style="display:flex;justify-content:space-between;gap:10px;align-items:center;flex-wrap:wrap">' +
          '<div><strong>' + conEsc(r.display_name || r.business_name || 'Unnamed person') + '</strong>' +
          '<div class="form-hint" style="margin:2px 0 0">' + conEsc(r.lifecycle_label || r.lifecycle || '') + (ids ? ' — ' + ids : '') + '</div></div>' +
          '<button class="btn btn-secondary btn-sm" onclick="conOpenPerson(\'' + conEsc(r.id) + '\')">Open</button>' +
        '</div></div></div>';
    }).join('');
  } catch (e) { out.innerHTML = conErr(e); }
}

/* ---- Masking: the screen never prints a full address ------------------------- */
function conMask(kind, value) {
  var v = value == null ? '' : String(value);
  if (!v) return '';
  if (v.indexOf('***') >= 0) return v;              // already masked by the service
  var at = v.indexOf('@');
  if (at > 0) return v.charAt(0) + '***' + v.slice(at);
  if (v.length > 4) return '***' + v.slice(-4);
  return '***';
}
function conMaskIdent(i) {
  if (!i) return 'address';
  return i.kind + ': ' + conMask(i.kind, i.value);
}

/* ---- Wording: the service's own vocabulary, in plain English ------------------ */
var CON_REASON_WORDS = {
  opt_out: 'Asked us to stop', revocation: 'Withdrew permission', do_not_contact: 'Do not contact',
  bounce: 'Address bounced', complaint: 'Marked as spam', invalid_identifier: 'Address is invalid',
  legal_hold: 'Legal hold', manual: 'Recorded by an operator', erasure: 'Erased'
};
function conReasonWord(r) {
  if (!r) return 'No reason given';
  return CON_REASON_WORDS[r] || String(r).replace(/_/g, ' ');
}
var CON_ACTION_WORDS = {
  granted: 'Granted', denied: 'Denied', revoked: 'Revoked', expired: 'Expired', bounced: 'Bounced',
  complained: 'Complained', suppressed: 'Suppressed (opt-out)', unsuppressed: 'Suppression lifted', unknown: 'Recorded'
};
function conWhen(ts) { return ts ? String(ts).replace('T', ' ').slice(0, 16) + ' UTC' : ''; }
function conDay(ts) { return ts ? String(ts).slice(0, 10) : ''; }
function conTimelineWord(t) {
  var d = (t && t.detail) || {};
  if (t.item === 'permission') return CON_ACTION_WORDS[d.action] || 'Permission ' + String(d.action || 'recorded').replace(/_/g, ' ');
  if (t.item === 'engagement') return 'Engaged (' + String(d.kind || 'engagement').replace(/_/g, ' ') + ')';
  if (t.item === 'capture') return 'Address added';
  if (t.item === 'decision') return d.allowed ? 'Contact checked — Allowed' : 'Contact checked — Denied';
  if (t.item === 'identity_change') return 'Person records changed';
  return 'Recorded';
}
function conTimelineSource(t) {
  var d = (t && t.detail) || {};
  var sys = d.source_system || d.caller_system || d.system || '';
  var rec = d.source_record_id || d.correlation_key || '';
  if (sys && rec) return sys + ' / ' + rec;
  return sys || rec || '';
}
function conExplain(el) {
  var box = document.getElementById('conGridWhy');
  if (!box) return;
  var allowed = el.getAttribute('data-allowed') === 'true';
  var expl = el.getAttribute('data-expl') || '';
  box.innerHTML = '<strong>' + (allowed ? 'Allowed' : 'Denied') + ':</strong> ' +
    conEsc(expl || 'The consent service gave no explanation.') +
    '<div class="form-hint" style="margin:2px 0 0">This is the consent service\'s own sentence — nothing is sent by reading it.</div>';
}

async function conOpenPerson(id) {
  var card = document.getElementById('conPersonCard');
  var box = document.getElementById('conPerson');
  if (!card || !box) return;
  card.style.display = '';
  box.innerHTML = '<div class="form-hint">Loading…</div>';
  try {
    var sum = await API.get('/consent/identities/' + encodeURIComponent(id) + '/permissions');
    var tl = [];
    try { tl = await API.get('/consent/identities/' + encodeURIComponent(id) + '/events?limit=200'); } catch (_) { tl = []; }
    var w = null;
    try { w = await API.get('/consent/identities/' + encodeURIComponent(id) + '/warm-eligibility'); } catch (_) {}
    var ident = (sum && sum.identity) || {};
    var idents = ident.identifiers || [];
    var byId = {};
    idents.forEach(function (x) { byId[x.id] = x; });
    var items = Array.isArray(tl) ? tl : [];

    /* Permission events carry the wording version/date and the event behind a suppression. */
    var permById = {};
    var grantByCell = {};
    items.forEach(function (t) {
      if (t && t.item === 'permission' && t.detail) {
        permById[t.id] = t.detail;
        if (t.detail.action === 'granted' && t.detail.identifier_id) {
          var k = t.detail.identifier_id + '|' + (t.detail.channel || '') + '|' + (t.detail.purpose || '');
          var prev = grantByCell[k];
          if (!prev || String(t.occurred_at) > String(prev.occurred_at)) grantByCell[k] = { occurred_at: t.occurred_at, d: t.detail };
        }
      }
    });

    var html = '<div data-con-person="' + conEsc(ident.id || id) + '">';

    /* Header: name, business, the lifecycle label exactly as the service returned it. */
    html += '<div style="display:flex;gap:10px;align-items:center;flex-wrap:wrap">' +
      '<h4 style="margin:0">' + conEsc(ident.display_name || ident.business_name || 'Unnamed person') + '</h4>' +
      '<span data-lifecycle-label="' + conEsc(ident.lifecycle || '') + '" style="background:#e2e8f0;color:#334155;padding:2px 8px;border-radius:10px;font-size:12px">' +
      conEsc(ident.lifecycle_label || '') + '</span></div>';
    if (ident.business_name && ident.display_name) {
      html += '<div class="form-hint" style="margin:2px 0 0">' + conEsc(ident.business_name) + '</div>';
    }
    var conflicts = idents.filter(function (x) { return x.in_conflict; });
    if (conflicts.length) {
      html += '<div class="alert alert-warning" role="status" data-con-conflict="true" style="margin:8px 0"><strong>Address in conflict.</strong> ' +
        conEsc(conflicts.map(conMaskIdent).join(', ')) + ' is also on another record. Review the match before contacting this person.</div>';
    }
    if (idents.length) {
      html += '<div class="form-hint" style="margin:6px 0 0" data-con-addresses="masked">Addresses on record (masked): ' +
        conEsc(idents.map(conMaskIdent).join(' · ')) + '</div>';
    }
    if (w && typeof w.eligible === 'boolean') {
      html += '<p class="form-hint" style="margin:8px 0 0"><strong>' +
        (w.eligible ? 'Warm record: CoreSwift may hold this contact.' : 'Not a warm record: CoreSwift may not add this person from outside.') +
        '</strong> ' + conEsc(w.reason || '') + '</p>';
    }

    /* Active suppressions ABOVE the grid, each with the event behind it. */
    var sups = ((sum && sum.suppressions) || []).filter(function (x) { return x.active; });
    html += '<h4 style="margin:14px 0 4px">Active suppressions (' + sups.length + ')</h4>';
    if (!sups.length) {
      html += '<p class="form-hint" data-con-empty="suppressions">No active suppressions. Nothing is blocking contact for this person.</p>';
    } else {
      html += '<div style="overflow-x:auto"><table class="table" style="width:100%;border-collapse:collapse" data-con-table="suppressions"><thead><tr>' +
        '<th style="text-align:left">Address</th><th style="text-align:left">Channel</th><th style="text-align:left">Purpose</th>' +
        '<th style="text-align:left">Reason</th><th style="text-align:left">Date</th><th style="text-align:left">Event</th></tr></thead><tbody>' +
        sups.map(function (x) {
          var ev = permById[x.event_id] || null;
          var addr = 'This person';
          if (x.target === 'identity') addr = 'This person';
          else if (ev && ev.identifier_id && byId[ev.identifier_id]) addr = conMaskIdent(byId[ev.identifier_id]);
          else addr = 'Address on this record';
          return '<tr data-suppression-event="' + conEsc(x.event_id) + '" data-suppression-reason="' + conEsc(x.reason || '') + '">' +
            '<td>' + conEsc(addr) + '</td>' +
            '<td>' + conEsc(x.channel || 'every channel') + '</td>' +
            '<td>' + conEsc(x.purpose || 'every purpose') + '</td>' +
            '<td>' + conEsc(conReasonWord(x.reason)) + '</td>' +
            '<td>' + conEsc(conDay(x.effective_from)) + '</td>' +
            '<td><code style="font-size:11px">' + conEsc(x.event_id) + '</code></td></tr>';
        }).join('') + '</tbody></table></div>';
    }

    /* Permission grid: one row per address and channel, a column per purpose. */
    var lines = (sum && sum.lines) || [];
    html += '<h4 style="margin:14px 0 4px">Permission now</h4>' +
      '<p class="form-hint" style="margin:0 0 6px">Every address on this person, every channel, every purpose — answered by the consent service just now. Each cell says Allowed or Denied in words, shows the wording version and the date on record, and opens the service\'s own explanation when selected.</p>';
    if (!lines.length) {
      html += '<p class="form-hint" data-con-empty="permissions">No permission is on file for this person yet. Nothing on file is not permission — a contact check answers Denied with the reason.</p>';
    } else {
      var PURPOSES = ['marketing', 'newsletter', 'prospecting', 'transactional', 'service', 'booking', 'support', 'contest_loyalty', 'other'];
      var byIdent = {};
      lines.forEach(function (l) { (byIdent[l.identifier_id] = byIdent[l.identifier_id] || []).push(l); });
      var order = idents.map(function (x) { return x.id; }).filter(function (x) { return byIdent[x]; });
      Object.keys(byIdent).forEach(function (x) { if (order.indexOf(x) < 0) order.push(x); });
      order.forEach(function (iid) {
        var ls = byIdent[iid];
        var identObj = byId[iid] || { kind: 'address', value: '' };
        var chans = [];
        ls.forEach(function (l) { if (chans.indexOf(l.channel) < 0) chans.push(l.channel); });
        var purposes = PURPOSES.filter(function (p) { return ls.some(function (l) { return l.purpose === p; }); });
        ls.forEach(function (l) { if (purposes.indexOf(l.purpose) < 0) purposes.push(l.purpose); });
        html += '<div style="margin:0 0 12px" data-con-address="' + conEsc(iid) + '">' +
          '<div style="font-weight:600;margin:6px 0 2px">' + conEsc(conMaskIdent(identObj)) + '</div>' +
          '<div style="overflow-x:auto"><table class="table" style="width:100%;border-collapse:collapse" data-con-grid="true"><thead><tr>' +
          '<th style="text-align:left">Channel</th>' +
          purposes.map(function (p) { return '<th style="text-align:left">' + conEsc(p) + '</th>'; }).join('') +
          '</tr></thead><tbody>' +
          chans.map(function (ch) {
            return '<tr data-channel="' + conEsc(ch) + '"><td>' + conEsc(ch) + '</td>' + purposes.map(function (p) {
              var l = ls.filter(function (x) { return x.channel === ch && x.purpose === p; })[0];
              if (!l) return '<td class="form-hint">Not offered on this channel</td>';
              var g = grantByCell[iid + '|' + ch + '|' + p];
              var wv = (g && g.d && g.d.wording_version)
                ? 'wording ' + conEsc(g.d.wording_version) + ' · ' + conEsc(conDay(g.occurred_at))
                : 'no wording on file';
              return '<td><button type="button" class="con-cell" data-cell-purpose="' + conEsc(p) + '" data-allowed="' + (l.allowed ? 'true' : 'false') + '" data-expl="' + conEsc(l.explanation || '') + '" onclick="conExplain(this)" style="border:0;background:none;padding:0;text-align:left;cursor:pointer">' +
                '<strong style="color:' + (l.allowed ? 'var(--success,#137333)' : 'var(--danger,#b3261e)') + '">' + (l.allowed ? 'Allowed' : 'Denied') + '</strong>' +
                '<div class="form-hint" style="margin:2px 0 0">' + wv + '</div></button></td>';
            }).join('') + '</tr>';
          }).join('') +
          '</tbody></table></div></div>';
      });
      html += '<div id="conGridWhy" role="status" style="background:#f1f5f9;padding:8px 10px;border-radius:6px;margin:6px 0 0"><span class="form-hint">Select a cell to read the consent service\'s own explanation.</span></div>';
    }

    /* Timeline: granted / revoked / bounced / complained / engaged, each with its source. */
    html += '<h4 style="margin:14px 0 4px">Timeline (' + items.length + ')</h4>';
    if (!items.length) {
      html += '<p class="form-hint" data-con-empty="timeline">No history yet for this person. Events appear here as soon as anything is recorded.</p>';
    } else {
      html += '<ul style="margin:0;padding-left:18px" data-con-list="timeline">' +
        items.map(function (t) {
          var d = (t && t.detail) || {};
          var src = conTimelineSource(t);
          var line = '<li style="margin:6px 0;font-size:13px" data-timeline-item="' + conEsc(t.item || '') + '" data-timeline-action="' + conEsc(d.action || d.kind || '') + '">' +
            '<strong>' + conEsc(conTimelineWord(t)) + '</strong>' +
            (d.channel ? ' · ' + conEsc(d.channel) : '') + (d.purpose ? ' · ' + conEsc(d.purpose) : '') +
            ' — ' + conEsc(conWhen(t.occurred_at)) +
            (src ? ' — source: <span data-timeline-source="true">' + conEsc(src) + '</span>' : ' — source: not recorded');
          if (t.item === 'permission') {
            line += '<details style="margin:2px 0 4px"><summary class="form-hint" style="cursor:pointer">Wording, version and who recorded it</summary>' +
              '<div class="form-hint" style="padding:4px 0 0">' +
              '<div>Wording' + (d.wording_version ? ' ' + conEsc(d.wording_version) : '') + ': ' + conEsc(d.wording_text || 'No wording was recorded for this event.') + '</div>' +
              '<div>Basis: ' + conEsc(String(d.basis || 'not stated').replace(/_/g, ' ')) + (d.reason ? ' · Reason: ' + conEsc(conReasonWord(d.reason)) : '') + '</div>' +
              '<div>Recorded by: ' + conEsc(d.recorded_by || d.actor_reference || 'not recorded') + (d.note ? ' · Note: ' + conEsc(d.note) : '') + '</div>' +
              '<div>Event: <code style="font-size:11px">' + conEsc(t.id) + '</code></div>' +
              '</div></details>';
          }
          return line + '</li>';
        }).join('') + '</ul>';
    }
    html += '<p class="form-hint" style="margin:10px 0 0">Events are never edited — a correction is recorded as a new event and appears at the top of this list.</p>';
    html += '<p class="form-hint" style="margin:6px 0 0">Guide: to merge or split two records, or export or erase one, an account administrator uses the same request through the API; this screen shows the record and its history.</p>';
    html += '</div>';
    box.innerHTML = html;
  } catch (e) { box.innerHTML = conErr(e); }
}

async function conCheck() {
  var out = document.getElementById('conCheckOut');
  if (!out) return;
  try {
    var subject = conSubject(document.getElementById('conCheckValue').value);
    var channel = document.getElementById('conCheckChannel').value;
    var purpose = document.getElementById('conCheckPurpose').value;
    out.innerHTML = '<div class="form-hint">Asking the consent service…</div>';
    var d = await API.post('/consent/checks', {
      subject: { identifier: subject }, channel: channel, purpose: purpose,
      correlation_key: conId('console-check')
    });
    CON.lastCheck = d;
    var verdict = d.allowed
      ? '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px" data-check-verdict="allowed"><strong>Allowed</strong> — ' + conEsc(d.reason || 'Permission is on record for this channel and purpose.') + '</div>'
      : '<div class="alert alert-error" role="alert" data-check-verdict="denied"><strong>Denied</strong> — ' + conEsc(d.reason || 'No permission is on record for this channel and purpose.') + '</div>';
    out.innerHTML = verdict +
      (d.next_action ? '<p class="form-hint" style="margin:6px 0 0" data-check-next="true">Next step: ' + conEsc(d.next_action) + '</p>' : '') +
      '<p class="form-hint" style="margin:6px 0 0">' + (d.allowed && d.valid_until ? 'This answer is good until ' + conEsc(conWhen(d.valid_until)) + '. ' : '') +
      'Decision <span data-decision-id="' + conEsc(d.decision_id || '') + '">' + conEsc(d.decision_id || '') + '</span> is on record; nothing was sent — this check is logged.</p>';
  } catch (e) { out.innerHTML = conErr(e); }
}

async function conRecordOptOut() {
  var out = document.getElementById('conOptOut');
  if (!out) return;
  try {
    var subject = conSubject(document.getElementById('conOptValue').value);
    var channel = document.getElementById('conOptChannel').value;
    var purpose = document.getElementById('conOptPurpose').value;
    var reason = document.getElementById('conOptReason').value;
    var now = new Date().toISOString();
    var event = {
      channel: channel,
      action: 'revoked',
      reason: reason,
      source: { system: 'coreswift', record_id: 'coreswift-console' },
      captured_at: now,
      actor: { kind: 'operator', reference: 'coreswift-console' },
      idempotency_key: conId('coreswift:console-opt-out')
    };
    if (purpose) event.purpose = purpose;
    out.innerHTML = '<div class="form-hint">Recording…</div>';
    var r = await API.post('/consent/events/suppression', { subject: { identifier: subject }, event: event });
    out.innerHTML = '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px"><strong>Recorded.</strong> ' +
      (r && r.replayed ? 'This exact request was already on file; nothing changed.' : 'Future contact checks for this person will now be refused for that channel and purpose.') +
      '</div><p class="form-hint" style="margin:6px 0 0">Guide: the person’s permission record and history now show this opt-out.</p>';
  } catch (e) { out.innerHTML = conErr(e); }
}

async function conLift() {
  var out = document.getElementById('conLiftOut');
  if (!out) return;
  try {
    var subject = conSubject(document.getElementById('conLiftValue').value);
    var channel = document.getElementById('conLiftChannel').value;
    var purpose = document.getElementById('conLiftPurpose').value;
    var lift = document.getElementById('conLiftKind').value;
    var now = new Date().toISOString();
    var event = {
      channel: channel,
      action: 'unsuppressed',
      lift: lift,
      source: { system: 'coreswift', record_id: 'coreswift-console' },
      captured_at: now,
      actor: { kind: 'operator', reference: 'coreswift-console' },
      idempotency_key: conId('coreswift:console-lift')
    };
    if (purpose) event.purpose = purpose;
    out.innerHTML = '<div class="form-hint">Recording the lift…</div>';
    var r = await API.post('/consent/events/suppression', { subject: { identifier: subject }, event: event });
    out.innerHTML = '<div class="alert" style="background:#e6f4ea;padding:10px;border-radius:6px"><strong>Lift recorded.</strong> ' +
      (r && r.replayed ? 'This exact request was already on file; nothing changed.' : 'The suppression no longer blocks that channel and purpose.') + '</div>';
  } catch (e) { out.innerHTML = conErr(e); }
}
