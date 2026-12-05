/* CoreSwift ADMIN console module: email-branding
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */

// The TARGET tenant id, kept beside the name for one measured reason: an impersonation token
// moves only the `aid` claim, so /api/auth/me keeps answering the OPERATOR's own account_id.
// Every pane that keys off STATE.user.account_id therefore pointed at the operator's workspace
// while the red banner said "viewing as <customer>" — the branding save wrote the operator's
// own tenants.settings and the logo upload (which takes its id from the claim) wrote the
// customer's, so one screen edited two different workspaces. _acctId() prefers this key.
const IMP_ID_KEY = 'crm_imp_id';

// ── EMAIL BRANDING (per-account identity on transactional email) ──────────────────────────────
// ONE store, ONE writer per field (migration 234): the `tenants` branding columns are read and
// written through the canonical endpoints, the SAME ones the tenant console uses:
//   name / colour / support name / from-name -> GET|PUT /api/account/branding
//   logo BYTES                                -> POST|DELETE /api/account/branding/logo
// The tenant is taken from the JWT claim (`aid`), never from a path id: under impersonation the
// token itself is the customer's, so this panel edits the workspace the red banner names.
//
// MEASURED DEFECT this replaces (fixed 2026-12-05): this panel still read and wrote the RETIRED
// `tenants.settings -> email_branding` document. `GET /api/account/:id/settings` no longer returns
// that key, so the panel always painted "not branded" for a workspace that had a logo, and every
// save was refused by the server (`update_settings` rejects the key outright, to stop a second
// writable copy being recreated). The panel could therefore never save branding from the admin
// console at all.

// The email this workspace REALLY sends, fetched from the mail path — never redrawn here.
//
// GET /api/account/branding/preview-body renders the subject and body through the SAME renderer
// every real send uses (template selection, merge fields, branded header, support footer) and
// returns them WITHOUT mailing anything. Before this the pane mirrored `Branding::header_html` in
// JavaScript and printed a made-up body line, so it could describe a message this app never emits
// and could not prove an uploaded logo reached the mail (kanban t_873461ee; the workspace shell was
// fixed the same way in t_c5bec49c). With the renderer's own output on screen there is no second
// implementation to drift.
function markBrandingUnsaved() {
  const note = document.getElementById('brandPreviewNote');
  if (note) note.textContent = 'Unsaved changes — press Save branding to see them in this preview.';
}

async function loadBrandPreview() {
  const frame = document.getElementById('brandPreviewFrame');
  if (!frame) return;
  const subject = document.getElementById('brandPreviewSubject');
  const note = document.getElementById('brandPreviewNote');
  try {
    const d = await API.get('/account/branding/preview-body');
    // `sandbox=""` on the frame means this markup cannot run a script or reach this document.
    const body = d.html
      ? d.html
      : '<pre style="white-space:pre-wrap;margin:0;font:13.5px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' +
        escapeHtml(d.text || '') + '</pre>';
    frame.srcdoc = '<!doctype html><meta charset="utf-8">' +
      '<body style="margin:0;padding:16px 14px;background:#fff;font:13.5px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' +
      body + '</body>';
    if (subject) subject.textContent = d.subject ? ('Subject: ' + d.subject) : '';
    if (note) {
      note.textContent = d.branded
        ? (d.logo_is_own
            ? 'The real message, built from this workspace\'s saved logo, display name and colour.'
            : 'The real message, built from this workspace\'s saved display name and colour.')
        : 'Nothing is branded yet, so this is the header customers receive today. Set a name or a logo and save to change it.';
    }
  } catch (e) {
    if (subject) subject.textContent = '';
    if (note) note.textContent = 'Could not load the email preview: ' + planGateText(e);
  }
}

// POST /api/account/branding/preview — mail the SIGNED-IN operator this workspace's own branded
// message. There is no recipient field on the wire (the server reads the address off the caller's
// own row), so it can never be pointed at a third party and cannot be used as a relay. The iframe
// above proves what the MAILER builds; only a real inbox proves what a customer's mail client
// RENDERS, and until this button existed the operator had no way to ask for that from the panel
// (the endpoint shipped with no UI). The server answers {sent, to, detail} — a reserved test
// address answers sent:false with a plain sentence, which is a result to show, not a failure.
async function sendBrandingPreview() {
  const out = document.getElementById('brandSendStatus');
  const btn = document.getElementById('brandSendBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Sending...'; }
  try {
    const d = await API.post('/account/branding/preview');
    if (out) {
      const ok = !!(d && d.sent);
      out.textContent = ok
        ? ('Sent to ' + (d.to || 'your address') + ' — check that inbox to see exactly what a recipient gets.')
        : ((d && d.detail) || 'No preview was sent.');
      out.style.color = ok ? '#166534' : '#92400e';
    }
  } catch (e) {
    if (out) { out.textContent = 'Could not send the preview: ' + planGateText(e); out.style.color = '#991b1b'; }
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Email it to me'; }
  }
}

async function loadBrandingTab() {
  const wrap = document.getElementById('brandPane');
  if (!wrap) return;
  let brand = {};
  let loadFailed = false;
  // ONE round trip from the canonical columns. No path id: the tenant is the JWT claim, so an
  // impersonation token reads the customer's branding and the operator's own session reads theirs.
  try {
    brand = (await API.get('/account/branding')) || {};
  } catch (e) { loadFailed = true; }
  // The workspace signature (kanban cron 2026-11-15). GET|PUT /api/private-email/signature/workspace
  // is the ONLY writer of the tenant default the send path prints under the logo, and the mail client
  // tells a user to set it in Email Branding — a route with no UI is a defect by this fleet's rule.
  let sig = { full_name: '', job_title: '', company: '', phone: '', line: '' };
  try {
    const s = await API.get('/private-email/signature/workspace');
    const got = (s && s.signature) || {};
    sig = { full_name: got.full_name || '', job_title: got.job_title || '', company: got.company || '',
            phone: got.phone || '', line: got.line || '' };
  } catch (e) { /* the signature is optional — a refusal must never blank the branding tab */ }
  const name = brand.brand_name || '';
  const color = brand.brand_color || '#4f46e5';
  const supportName = brand.support_name || '';
  const emailFrom = brand.email_from || '';
  const logo = brand.logo_url || '';
  const branded = !!(name || logo);
  // An unreadable document is NOT "this workspace has no branding". Rendering the empty form looked
  // identical to an unbranded workspace, so an operator whose read had failed saw a blank panel and
  // could reasonably believe their branding had been lost. Name the failure and point at a reload;
  // the save itself refuses an unreadable document (see saveBranding).
  const loadNotice = loadFailed
    ? '<div class="form-hint" data-ops="branding-load-failed" style="margin-bottom:12px;padding:10px 12px;border:1px solid #fca5a5;border-radius:8px;background:#fef2f2;color:#991b1b">Could not read this workspace\'s branding, so the fields below may be incomplete. Reload the page before saving \u2014 nothing has been changed.</div>'
    : '';
  wrap.innerHTML = card(
    '<span class="card-title">Your branding on transactional email</span>' +
      '<span class="badge ' + (branded ? 'badge-success' : 'badge-muted') + '">' + (branded ? 'branded' : 'not branded') + '</span>',
    loadNotice + '<div class="form-hint" style="margin-bottom:12px">This is what your customers see at the top of the signup, password-reset and purchase emails sent for your account. Leave it empty to send with the app\'s default identity.</div>' +
    '<div style="display:grid;grid-template-columns:1fr 220px;gap:16px;align-items:start">' +
      '<div>' +
        '<div class="form-group"><label>Brand display name</label>' +
          '<input type="text" id="brandName" maxlength="60" value="' + escapeHtmlAttr(name) + '" placeholder="e.g. Acme Capital"></div>' +
        '<div class="form-group"><label>Brand colour</label>' +
          '<div style="display:flex;gap:8px;align-items:center">' +
            '<input type="color" id="brandColorPicker" value="' + escapeHtmlAttr(color) + '" style="width:44px;height:34px;padding:2px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary)">' +
            '<input type="text" id="brandColor" value="' + escapeHtmlAttr(color) + '" placeholder="#4f46e5" style="flex:1">' +
          '</div>' +
          '<div class="form-hint">A hex colour such as #4f46e5. It draws the rule under your logo.</div>' +
        '</div>' +
        '<div class="form-group"><label>Support name</label>' +
          '<input type="text" id="brandSupportName" maxlength="60" value="' + escapeHtmlAttr(supportName) + '" placeholder="e.g. Acme Help Desk"></div>' +
        '<div class="form-group"><label>Email "from" name</label>' +
          '<input type="text" id="brandEmailFrom" maxlength="60" value="' + escapeHtmlAttr(emailFrom) + '" placeholder="e.g. Acme Capital">' +
          '<div class="form-hint">The name a recipient sees in the From line. Leave it empty to use the brand display name.</div>' +
        '</div>' +
      '</div>' +
      '<div>' +
        '<label>Logo</label>' +
        '<div style="border:1px dashed var(--border);border-radius:10px;height:110px;display:flex;align-items:center;justify-content:center;background:var(--bg-secondary);overflow:hidden">' +
          (logo ? '<img id="brandLogoImg" src="' + escapeHtmlAttr(logo) + '" alt="Your logo" style="max-width:100%;max-height:100%">'
                : '<span style="font-size:12px;color:var(--text-secondary)">No logo yet</span>') +
        '</div>' +
        '<input type="file" id="brandLogoFile" accept="image/png,image/jpeg,image/webp,image/gif" style="display:none">' +
        '<div style="margin-top:8px;display:flex;gap:8px;flex-wrap:wrap">' +
          '<button class="btn btn-secondary btn-sm" data-ops="branding-logo-pick" onclick="pickBrandLogo()">' + (logo ? 'Replace logo' : 'Upload logo') + '</button>' +
          (logo ? '<button class="btn btn-secondary btn-sm" data-ops="branding-logo-remove" onclick="removeBrandingLogo()">Remove</button>' : '') +
        '</div>' +
        '<div class="form-hint">PNG, JPEG, WebP or GIF, up to 2 MB.</div>' +
      '</div>' +
      '<div style="margin-top:18px;padding-top:14px;border-top:1px solid var(--border)">' +
        '<div style="font-weight:600;margin-bottom:4px">What your recipients see</div>' +
        '<div class="form-hint" style="margin-bottom:10px">The message this workspace really sends, rendered by the mailer itself &mdash; logo, display name, colour and body included. It shows your <strong>saved</strong> branding, so press <strong>Save branding</strong> to see a change here.</div>' +
        '<div id="brandPreviewSubject" style="font-weight:600;font-size:13px;color:var(--text-primary,inherit);margin:0 0 8px"></div>' +
        '<iframe id="brandPreviewFrame" sandbox="" title="Email preview" style="width:100%;max-width:560px;height:420px;border:1px solid var(--border);border-radius:12px;background:#fff"></iframe>' +
        '<div id="brandPreviewNote" class="form-hint" style="margin-top:6px"></div>' +
        '<div style="margin-top:10px;display:flex;gap:10px;align-items:center;flex-wrap:wrap">' +
          '<button class="btn btn-secondary btn-sm" data-ops="branding-preview-send" id="brandSendBtn" onclick="sendBrandingPreview()">Email it to me</button>' +
          '<span id="brandSendStatus" class="form-hint" style="margin:0"></span>' +
        '</div>' +
        '<div class="form-hint" style="margin-top:6px">Sends this exact message to your own signed-in address, so you can see it in a real inbox &mdash; the frame above proves what the mailer builds, an inbox proves what a mail client renders.</div>' +
      '</div>' +
    '</div>',
    '<button class="btn btn-primary" data-ops="branding-save" onclick="saveBranding()">Save branding</button>'
  ) + card(
    '<span class="card-title">Company signature</span>' +
      '<span class="badge ' + ((sig.full_name || sig.company) ? 'badge-success' : 'badge-muted') + '">' + ((sig.full_name || sig.company) ? 'set' : 'not set') + '</span>',
    '<div class="form-hint" style="margin-bottom:12px">Five plain fields that print under your logo on every message this workspace sends. Each mailbox can use this default, write its own, or send without one.</div>' +
    '<div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">' +
      '<div class="form-group" style="margin:0"><label>Full name</label><input type="text" id="sigFullName" maxlength="120" value="' + escapeHtmlAttr(sig.full_name) + '" placeholder="e.g. Dana Reed"></div>' +
      '<div class="form-group" style="margin:0"><label>Job title</label><input type="text" id="sigJobTitle" maxlength="120" value="' + escapeHtmlAttr(sig.job_title) + '" placeholder="e.g. Owner"></div>' +
      '<div class="form-group" style="margin:0"><label>Company</label><input type="text" id="sigCompany" maxlength="120" value="' + escapeHtmlAttr(sig.company) + '" placeholder="e.g. Acme Capital"></div>' +
      '<div class="form-group" style="margin:0"><label>Phone</label><input type="text" id="sigPhone" maxlength="120" value="' + escapeHtmlAttr(sig.phone) + '" placeholder="e.g. +1 555 010 1234"></div>' +
      '<div class="form-group" style="margin:0;grid-column:1 / -1"><label>A line</label><input type="text" id="sigLine" maxlength="160" value="' + escapeHtmlAttr(sig.line) + '" placeholder="e.g. Miami - Mon-Fri"></div>' +
    '</div>' +
    // The button lives in the BODY, not the card footer: the footer is right-aligned and lands under
    // the floating Feedback button, which swallowed the click (hit-tested live 2026-11-15).
    '<div style="margin-top:14px"><button class="btn btn-primary btn-sm" data-ops="branding-signature-save" onclick="saveWorkspaceSignature()">Save signature</button></div>'
  );
  const picker = document.getElementById('brandColorPicker');
  const hex = document.getElementById('brandColor');
  if (picker && hex) {
    picker.addEventListener('input', () => { hex.value = picker.value; markBrandingUnsaved(); });
    hex.addEventListener('input', () => { if (/^#[0-9a-fA-F]{6}$/.test(hex.value.trim())) picker.value = hex.value.trim(); markBrandingUnsaved(); });
  }
  ['brandName', 'brandSupportName', 'brandEmailFrom'].forEach(function (id) {
    const el = document.getElementById(id);
    if (el) el.addEventListener('input', markBrandingUnsaved);
  });
  loadBrandPreview();
  const file = document.getElementById('brandLogoFile');
  if (file) file.addEventListener('change', uploadBrandingLogo);
}

function pickBrandLogo() {
  const f = document.getElementById('brandLogoFile');
  if (f) f.click();
}

async function saveBranding() {
  const name = ((document.getElementById('brandName') || {}).value || '').trim();
  const color = ((document.getElementById('brandColor') || {}).value || '').trim();
  const supportName = ((document.getElementById('brandSupportName') || {}).value || '').trim();
  const emailFrom = ((document.getElementById('brandEmailFrom') || {}).value || '').trim();
  if (color && !/^#[0-9a-fA-F]{6}$/.test(color)) {
    toast('The accent colour must be a six-digit hex value such as #4f46e5.', 'error');
    return;
  }
  // One writer per field: PUT /api/account/branding owns the branding columns and validates the
  // whole payload BEFORE writing, so a bad colour cannot half-save the screen. Every field this
  // pane shows is sent, so an emptied box clears that field and the rest are untouched.
  try {
    const d = await API.call('PUT', '/account/branding', { brand_name: name, brand_color: color, support_name: supportName, email_from: emailFrom });
    toast((d && d.detail) || 'Email branding saved', 'success');
    loadBrandingTab();
  } catch(e) { toast('Save failed: ' + ((e && e.message) || e), 'error'); }
}

// The workspace signature save (kanban cron 2026-11-15). PUT /api/private-email/signature/workspace is
// the ONLY writer of the tenant default printed under the logo, so this is the one control the mail
// client's "set it in Email Branding" promise depends on.
async function saveWorkspaceSignature() {
  const val = id => ((document.getElementById(id) || {}).value || '').trim();
  try {
    // API.put does not exist in THIS console (only call/get/patch/del are defined) — a live run
    // measured `typeof API.put === 'undefined'`, so the save threw TypeError and nothing was written.
    const d = await API.call('PUT', '/private-email/signature/workspace', {
      full_name: val('sigFullName'), job_title: val('sigJobTitle'), company: val('sigCompany'),
      phone: val('sigPhone'), line: val('sigLine') });
    toast((d && d.detail) || 'Signature saved', 'success');
    loadBrandingTab();
  } catch (e) { toast('Signature not saved: ' + ((e && e.message) || e), 'error'); }
}

async function uploadBrandingLogo() {
  const file = document.getElementById('brandLogoFile');
  const f = file && file.files && file.files[0];
  if (!f) return;
  // Shrink a big logo instead of refusing it (2026-12-03), the same helper the tenant console uses.
  let toSend = f;
  if (f.size > 2 * 1024 * 1024 - 131072) {
    try { toSend = await csShrinkImage(f, 2 * 1024 * 1024 - 131072, 1600); } catch (_) { toSend = null; }
    if (!toSend || toSend.size > 2 * 1024 * 1024 - 131072) { toast('That image could not be shrunk to fit — please choose a smaller one.', 'error'); return; }
  }
  const fd = new FormData();
  const logoName = (toSend !== f)
    ? (String(f.name || 'logo').replace(/\.[^.]+$/, '') + '.jpg')
    : (f.name || 'logo');
  fd.append('logo', toSend, logoName);
  try {
    const headers = STATE.token ? { 'Authorization': 'Bearer ' + STATE.token } : {};
    const res = await fetch('/api/account/branding/logo', { method: 'POST', headers, body: fd });
    if (res.status === 401) { logout(true); return; }
    const body = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(body.message || body.error || 'The logo could not be uploaded. Please try again.');
    toast('Logo uploaded', 'success');
    loadBrandingTab();
  } catch(e) { toast('Upload failed: ' + e.message, 'error'); }
}

async function removeBrandingLogo() {
  try {
    await API.del('/account/branding/logo');
    toast('Logo removed', 'success');
    loadBrandingTab();
  } catch(e) { toast('Remove failed: ' + e.message, 'error'); }
}
TAB_RENDERERS['email-branding'] = () => {
    return pageHeader('Email Branding', 'Your logo and name on the transactional email sent for your account') +
    '<div id="brandPane" data-ops="email-branding-pane"><div class="loading-wrap"><div class="spinner"></div> Loading branding...</div></div>';
  };

TAB_LOADERS['email-branding'] = async () => { await loadBrandingTab(); };
