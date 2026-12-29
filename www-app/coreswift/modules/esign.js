/* CoreSwift console module: e-signatures (kanban t_f606caf8, Card 5)
 * A "Require signature" request on a sent quote or an uploaded PDF. The signer opens /sign/<code>
 * on their phone, types (or draws) their name and ticks the box agreeing to sign electronically.
 * Signing writes ONE signing record (name, email, time, IP address, browser, document fingerprint
 * — the SHA-256 of the locked file), builds the finished PDF, emails a copy to BOTH sides with a
 * link that expires, and saves the document on the contact. A sent document is locked; the
 * signing record can be added to but never edited or deleted. Own testing only until a lawyer
 * has reviewed the consent wording — the screen says so while that is true.
 */

const ES_STATE = { docs: [], detail: null, contacts: [], file: null, testingOnly: true, notice: '' };

const ES_STATUS_LABEL = { draft: 'Draft', sent: 'Sent — waiting for signature', signed: 'Signed', declined: 'Declined', void: 'Withdrawn' };

function esStatusBadge(s) {
  const cls = s === 'signed' ? 'badge-success' : (s === 'declined' || s === 'void') ? 'badge-error'
    : s === 'sent' ? 'badge-warning' : 'badge-muted';
  return '<span class="badge ' + cls + '">' + escapeHtml(ES_STATUS_LABEL[s] || s) + '</span>';
}

TAB_RENDERERS['esign'] = function esignRenderer() {
  return pageHeader('E-signatures',
      'Send a quote or a PDF to be signed, and keep the signing record',
      '<button class="btn btn-secondary btn-sm" onclick="esLoadAll()">Refresh</button>' +
      '<button class="btn btn-primary btn-sm" onclick="esOpenForm()">+ New signature request</button>') +
    '<div class="config-desc" id="esignGuideLine" style="margin:-4px 0 12px">' +
      'Press <strong>+ New signature request</strong> to upload a PDF, or tick <strong>Require signature</strong> on a quote before you send it. ' +
      'The signer opens the signing link on their phone, types or draws their name and ticks the box agreeing to sign electronically. ' +
      'Signing locks the file to its fingerprint (SHA-256) and records the signer, time, IP address, browser and fingerprint in the finished PDF. ' +
      'A copy is emailed to both sides with a link that expires. A sent document is locked \u2014 any change needs a new signature request. ' +
      'The signing record can be added to but never edited or deleted.' +
    '</div>' +
    '<div id="esNotice"></div>' +
    '<div id="esFormBox"></div>' +
    '<div id="esDetailBox"></div>' +
    '<div class="card"><h3 style="margin-top:0">Signature requests</h3>' +
      '<div id="esList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>';
};

TAB_LOADERS['esign'] = function () { esLoadAll(); };

async function esLoadAll() {
  await Promise.all([esLoadContacts(), esLoadDocs()]);
}

async function esLoadContacts() {
  try {
    const d = await API.get('/contacts?limit=100');
    ES_STATE.contacts = (d && d.contacts) || [];
  } catch (_) { ES_STATE.contacts = ES_STATE.contacts || []; }
}

async function esLoadDocs() {
  const el = document.getElementById('esList');
  if (!el) return;
  try {
    const d = await API.get('/esign');
    ES_STATE.docs = (d && d.documents) || [];
    ES_STATE.testingOnly = !!(d && d.testing_only);
    ES_STATE.notice = (d && d.testing_notice) || '';
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read signature requests: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  const nb = document.getElementById('esNotice');
  if (nb) {
    nb.innerHTML = (ES_STATE.testingOnly && ES_STATE.notice)
      ? '<div class="card" style="border-left:3px solid var(--warning);margin-bottom:14px"><strong>Testing only.</strong> ' + escapeHtml(ES_STATE.notice) + '</div>'
      : '';
  }
  if (!ES_STATE.docs.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No signature requests yet. Press <strong>+ New signature request</strong> to send your first PDF, or tick Require signature on a quote.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Document</th><th>Signer</th><th>Source</th><th>Status</th><th>Sent</th><th>Signed</th></tr></thead><tbody>';
  ES_STATE.docs.forEach(function (r) {
    h += '<tr><td><a href="#" onclick="esOpenDetail(\'' + escapeHtmlAttr(r.id) + '\');return false"><strong>' + escapeHtml(r.title) + '</strong></a></td>' +
      '<td>' + escapeHtml(r.signer_name ? r.signer_name + ' — ' : '') + escapeHtml(r.signer_email || '') + '</td>' +
      '<td>' + (r.source === 'quote' ? 'Quote' : 'Uploaded PDF') + '</td>' +
      '<td>' + esStatusBadge(r.status) + '</td>' +
      '<td>' + (r.sent_at ? escapeHtml(new Date(r.sent_at).toLocaleString()) : '—') + '</td>' +
      '<td>' + (r.signed_at ? escapeHtml(new Date(r.signed_at).toLocaleString()) : '—') + '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

// ── new signature request (uploaded PDF) ─────────────────────────────────────────────────────

function esOpenForm() {
  ES_STATE.file = null;
  const box = document.getElementById('esFormBox');
  if (!box) return;
  let contactOpts = '<option value="">No contact (only the signer\u2019s email)</option>';
  (ES_STATE.contacts || []).forEach(function (c) {
    const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
    contactOpts += '<option value="' + escapeHtmlAttr(c.id) + '">' + escapeHtml(name + (c.email ? ' — ' + c.email : '')) + '</option>';
  });
  box.innerHTML = card('New signature request',
    '<div class="form-group"><label for="esTitle">Document title</label><input type="text" id="esTitle" placeholder="e.g. Service agreement — March"></div>' +
    '<div class="form-group"><label for="esFile">PDF file</label><input type="file" id="esFile" accept="application/pdf" onchange="esPickFile()">' +
      '<small style="color:var(--text-secondary)" id="esFileInfo">Up to 6 MB. The file is stored privately and opened with links that expire.</small></div>' +
    '<div style="display:flex;gap:12px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="esSignerName">Signer\u2019s name</label><input type="text" id="esSignerName" placeholder="Who signs"></div>' +
      '<div class="form-group"><label for="esSignerEmail">Signer\u2019s email</label><input type="text" id="esSignerEmail" placeholder="signer@example.com"></div>' +
    '</div>' +
    '<div style="display:flex;gap:12px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="esCopyTo">Copy to (the other side)</label><input type="text" id="esCopyTo" placeholder="you@yourbusiness.com"></div>' +
      '<div class="form-group"><label for="esDueDays">Not signed after (days)</label><input type="number" id="esDueDays" min="1" max="365" value="3"></div>' +
    '</div>' +
    '<div class="form-group"><label for="esContactId">Contact (saves the document on their record)</label><select id="esContactId">' + contactOpts + '</select></div>' +
    '<div class="form-group"><label for="esMessage">Message to the signer (optional)</label><textarea id="esMessage" rows="2"></textarea></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<button class="btn btn-primary btn-sm" id="esSaveBtn" onclick="esCreate()">Save draft</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="esCloseForm()">Cancel</button>' +
    '</div>' +
    '<div id="esFormMsg" class="config-desc" style="margin-top:6px"></div>', '');
  if (box.scrollIntoView) box.scrollIntoView({ block: 'start', behavior: 'smooth' });
}

function esCloseForm() {
  const box = document.getElementById('esFormBox');
  if (box) box.innerHTML = '';
}

function esPickFile() {
  ES_STATE.file = null;
  const inp = document.getElementById('esFile');
  const info = document.getElementById('esFileInfo');
  const f = inp && inp.files && inp.files[0];
  if (!f) return;
  if (f.type !== 'application/pdf' && !/\.pdf$/i.test(f.name)) {
    if (info) info.textContent = 'That is not a PDF file — only PDFs can be sent for signature.';
    return;
  }
  if (f.size > 6 * 1024 * 1024) {
    if (info) info.textContent = 'That file is larger than 6 MB — split or compress it first.';
    return;
  }
  ES_STATE.file = f;
  if (info) info.textContent = 'Chosen: ' + f.name + ' (' + Math.max(1, Math.round(f.size / 1024)) + ' KB)';
}

function esReadFile(f) {
  return new Promise(function (resolve, reject) {
    const r = new FileReader();
    r.onload = function () {
      const s = String(r.result || '');
      const i = s.indexOf('base64,');
      resolve(i >= 0 ? s.slice(i + 7) : s);
    };
    r.onerror = function () { reject(new Error('The file could not be read')); };
    r.readAsDataURL(f);
  });
}

async function esCreate() {
  const msg = document.getElementById('esFormMsg');
  const title = ((document.getElementById('esTitle') || {}).value || '').trim();
  const signerEmail = ((document.getElementById('esSignerEmail') || {}).value || '').trim();
  if (!title) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Give the document a title.</span>'; return; }
  if (!ES_STATE.file) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Choose the PDF file to sign.</span>'; return; }
  if (!signerEmail) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">The signer needs an email address.</span>'; return; }
  const btn = document.getElementById('esSaveBtn');
  if (btn) btn.disabled = true;
  try {
    const b64 = await esReadFile(ES_STATE.file);
    const body = {
      title: title,
      contact_id: ((document.getElementById('esContactId') || {}).value) || null,
      signer_name: ((document.getElementById('esSignerName') || {}).value || '').trim() || null,
      signer_email: signerEmail,
      copy_to_email: ((document.getElementById('esCopyTo') || {}).value || '').trim() || null,
      message: ((document.getElementById('esMessage') || {}).value || '').trim() || null,
      due_days: parseInt(((document.getElementById('esDueDays') || {}).value) || '3', 10) || 3,
      filename: ES_STATE.file.name,
      pdf_base64: b64
    };
    const d = await API.post('/esign', body);
    ES_STATE.detail = d;
    esCloseForm();
    toast('Draft saved — press Send request to lock it and email the signer', 'success');
    esLoadDocs();
    esRenderDetail();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
    if (btn) btn.disabled = false;
  }
}

// ── one request: records, fingerprints, send / void / links ─────────────────────────────────

async function esOpenDetail(id) {
  try {
    ES_STATE.detail = await API.get('/esign/' + encodeURIComponent(id));
    esRenderDetail();
    const el = document.getElementById('esDetailBox');
    if (el && el.scrollIntoView) el.scrollIntoView({ block: 'start', behavior: 'smooth' });
  } catch (e) { toast('Signature request: ' + e.message, 'error'); }
}

function esRenderDetail() {
  const box = document.getElementById('esDetailBox');
  const d = ES_STATE.detail;
  if (!box) return;
  if (!d) { box.innerHTML = ''; return; }
  const recs = (d.records || []).map(function (r) {
    const when = r.created_at ? new Date(r.created_at).toLocaleString() : '';
    if (r.kind === 'signed') {
      return '<div style="border-left:3px solid var(--success);padding:8px 10px;margin:8px 0;background:var(--bg-subtle)">' +
        '<strong>Signed</strong> — ' + escapeHtml(r.signer_name || '') + ' (' + escapeHtml(r.signer_email || '') + ') · ' + escapeHtml(when) + '<br>' +
        '<span class="config-desc">IP address: ' + escapeHtml(r.ip || '—') + ' · Browser: ' + escapeHtml(r.browser || '—') + '<br>' +
        'Document fingerprint (SHA-256): ' + escapeHtml(r.document_sha256 || '') + '<br>' +
        'Signed copy fingerprint (SHA-256): ' + escapeHtml(r.signed_pdf_sha256 || '') + '<br>' +
        'Consent box ticked: yes · Drawn signature: ' + (r.drawn ? 'yes' : 'no (typed name)') + (r.testing_only ? ' · <strong>Testing-only wording</strong>' : '') + '</span>' +
        '<div class="config-desc" style="margin-top:4px">Consent wording shown: ' + escapeHtml(r.consent_text || '') + '</div></div>';
    }
    return '<div class="config-desc">' + escapeHtml(when) + ' — <strong>' + escapeHtml(r.kind) + '</strong>' +
      (r.signer_email ? ' · ' + escapeHtml(r.signer_email) : '') + '</div>';
  }).join('') || '<div class="config-desc">No record yet.</div>';
  const isDraft = d.status === 'draft';
  const isSent = d.status === 'sent';
  const isSigned = d.status === 'signed';
  const btns =
    (isDraft ? '<button class="btn btn-primary btn-sm" onclick="esSend()">Send request</button> ' +
      '<button class="btn btn-ghost btn-sm" onclick="esVoid()">Withdraw</button> ' +
      '<button class="btn btn-ghost btn-sm" onclick="esDelete()">Delete draft</button>' : '') +
    (isSent ? '<button class="btn btn-secondary btn-sm" onclick="esCopyLink()">Copy signing link</button> ' +
      '<button class="btn btn-ghost btn-sm" onclick="esVoid()">Withdraw</button>' : '') +
    (isSigned ? '<button class="btn btn-primary btn-sm" onclick="esOpenPdf()">Open the finished PDF (link expires in 5 minutes)</button> ' +
      '<button class="btn btn-secondary btn-sm" onclick="esVerify()">Check the fingerprint</button>' : '');
  const html =
    '<div class="form-group"><label>Signing link (send this to the signer)</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap"><input type="text" id="esSignUrl" readonly value="' + escapeHtmlAttr(d.sign_url || '') + '" style="flex:1;min-width:240px">' +
      '<button class="btn btn-secondary btn-sm" onclick="esCopyLink()">Copy link</button></div>' +
      '<small style="color:var(--text-secondary)">' + (isDraft ? 'Draft \u2014 the link starts working the moment you press Send request.' : 'The link works on a phone. The signer ticks the box agreeing to sign electronically before signing.') + '</small></div>' +
    '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:10px">' +
      esStatusBadge(d.status) +
      '<span class="config-desc">' + (d.source === 'quote' ? 'From a quote' : 'Uploaded PDF') + '</span>' +
      (d.signer_name ? '<span class="config-desc">For ' + escapeHtml(d.signer_name) + '</span>' : '') +
      '<span class="config-desc">Signer: ' + escapeHtml(d.signer_email || '') + '</span>' +
      (d.copy_to_email ? '<span class="config-desc">Copy to: ' + escapeHtml(d.copy_to_email) + '</span>' : '') +
      '<span class="config-desc">Not signed after ' + escapeHtml(String(d.due_days || 3)) + ' days</span>' +
    '</div>' +
    (d.fingerprint ? '<div class="config-desc" style="word-break:break-all"><strong>Document fingerprint (SHA-256):</strong> ' + escapeHtml(d.fingerprint) + '</div>' : '') +
    (d.signed_sha256 ? '<div class="config-desc" style="word-break:break-all"><strong>Signed copy fingerprint (SHA-256):</strong> ' + escapeHtml(d.signed_sha256) + '</div>' : '') +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:12px">' + btns + '</div>' +
    '<div id="esVerifyBox" class="config-desc" style="margin-top:8px"></div>' +
    '<div style="margin-top:10px"><strong>Signing record (append-only)</strong>' + recs + '</div>';
  box.innerHTML = card(escapeHtml(d.title), html, '');
}

function esCopyLink() {
  const el = document.getElementById('esSignUrl');
  if (!el) return;
  el.select();
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(el.value).then(function () { toast('Link copied', 'success'); }, function () { toast('Copy failed — select the link and copy it', 'error'); });
  } else {
    try { document.execCommand('copy'); toast('Link copied', 'success'); } catch (_) { toast('Copy failed — select the link and copy it', 'error'); }
  }
}

async function esSend() {
  if (!ES_STATE.detail) return;
  if (!confirmThen('Send this request? It locks the document to its fingerprint and emails the signer the signing link. After that the document cannot be edited — any change needs a new signature request.')) return;
  try {
    ES_STATE.detail = await API.post('/esign/' + encodeURIComponent(ES_STATE.detail.id) + '/send', {});
    toast('Request sent', 'success');
    esRenderDetail();
    esLoadDocs();
  } catch (e) { toast('Send failed: ' + e.message, 'error'); }
}

async function esVoid() {
  if (!ES_STATE.detail) return;
  if (!confirmThen('Withdraw this signature request? The signing link stops working.')) return;
  try {
    ES_STATE.detail = await API.post('/esign/' + encodeURIComponent(ES_STATE.detail.id) + '/void', {});
    toast('Request withdrawn', 'success');
    esRenderDetail();
    esLoadDocs();
  } catch (e) { toast('Withdraw failed: ' + e.message, 'error'); }
}

async function esDelete() {
  if (!ES_STATE.detail) return;
  if (!confirmThen('Delete this draft? This cannot be undone.')) return;
  try {
    await API.del('/esign/' + encodeURIComponent(ES_STATE.detail.id));
    ES_STATE.detail = null;
    esRenderDetail();
    toast('Draft deleted', 'success');
    esLoadDocs();
  } catch (e) { toast('Delete failed: ' + e.message, 'error'); }
}

async function esOpenPdf() {
  if (!ES_STATE.detail) return;
  try {
    const d = await API.get('/esign/' + encodeURIComponent(ES_STATE.detail.id) + '/download-link');
    if (d && d.url) window.open(d.url, '_blank', 'noopener');
  } catch (e) { toast('Link: ' + e.message, 'error'); }
}

async function esVerify() {
  if (!ES_STATE.detail) return;
  const box = document.getElementById('esVerifyBox');
  try {
    const v = await API.get('/esign/' + encodeURIComponent(ES_STATE.detail.id) + '/verify');
    if (box) {
      box.innerHTML = v.ok
        ? '<span style="color:var(--success)"><strong>Fingerprint check passed.</strong> The stored document and the signed copy still match the locked fingerprints and the signing record.</span>'
        : '<span style="color:var(--error)"><strong>Fingerprint check FAILED.</strong> A stored file no longer matches the locked fingerprint. Do not trust this document.</span>';
    }
  } catch (e) {
    if (box) box.innerHTML = '<span style="color:var(--error)">Could not check the fingerprint: ' + escapeHtml(e.message || String(e)) + '</span>';
  }
}
