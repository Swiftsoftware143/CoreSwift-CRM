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
    // The BUSINESS PROFILE's UI door (kanban t_59a1d612 / t_f88afff0). /api/business-profile shipped
    // with an API, a token catalogue and an MCP door but no console: the ONE record every signature,
    // email, broadcast, automation and AI draft reads for company/address/phone/website was only
    // writable by curl. Editing the phone here changes it everywhere, because every send path renders
    // {{business.*}} from this record at send time.
    '<span class="card-title">Business profile</span>' +
      '<span class="badge badge-muted" id="bizProfBadge">&#8230;</span>',
    '<div class="form-hint" style="margin-bottom:12px">One record per workspace: the name, address, phone and website your emails, signatures, broadcasts and automations print. Change the phone once here and every message that uses the <strong>{{business.phone}}</strong> token shows the new number.</div>' +
    '<div id="bizProfNotice" class="form-hint" style="margin-bottom:10px"></div>' +
    '<div style="display:grid;grid-template-columns:1fr 1fr;gap:12px">' +
      '<div class="form-group" style="margin:0"><label>Business name</label><input type="text" id="bpTradingName" maxlength="120" placeholder="e.g. Acme Capital"></div>' +
      '<div class="form-group" style="margin:0"><label>Legal name</label><input type="text" id="bpLegalName" maxlength="120" placeholder="e.g. Acme Capital LLC"></div>' +
      '<div class="form-group" style="margin:0"><label>Phone</label><input type="text" id="bpPhone" maxlength="40" placeholder="e.g. +1 305 555 0100"></div>' +
      '<div class="form-group" style="margin:0"><label>Website</label><input type="text" id="bpWebsite" maxlength="200" placeholder="e.g. https://acme.com"></div>' +
      '<div class="form-group" style="margin:0;grid-column:1 / -1"><label>Address line 1</label><input type="text" id="bpAddr1" maxlength="200" placeholder="e.g. 100 Biscayne Blvd"></div>' +
      '<div class="form-group" style="margin:0;grid-column:1 / -1"><label>Address line 2</label><input type="text" id="bpAddr2" maxlength="200" placeholder="Suite, floor (optional)"></div>' +
      '<div class="form-group" style="margin:0"><label>City</label><input type="text" id="bpCity" maxlength="120" placeholder="e.g. Miami"></div>' +
      '<div class="form-group" style="margin:0"><label>State or region</label><input type="text" id="bpRegion" maxlength="120" placeholder="e.g. FL"></div>' +
      '<div class="form-group" style="margin:0"><label>Postal code</label><input type="text" id="bpPostal" maxlength="30" placeholder="e.g. 33132"></div>' +
      '<div class="form-group" style="margin:0"><label>Country</label><input type="text" id="bpCountry" maxlength="120" placeholder="e.g. United States"></div>' +
      '<div class="form-group" style="margin:0"><label>Support email</label><input type="text" id="bpSupportEmail" maxlength="200" placeholder="e.g. support@acme.com"></div>' +
      '<div class="form-group" style="margin:0"><label>Review link</label><input type="text" id="bpReviewLink" maxlength="200" placeholder="e.g. https://g.page/acme"></div>' +
      '<div class="form-group" style="margin:0"><label>Sender name</label><input type="text" id="bpSenderName" maxlength="120" placeholder="e.g. Dana Reed"></div>' +
      '<div class="form-group" style="margin:0"><label>Sender title</label><input type="text" id="bpSenderTitle" maxlength="120" placeholder="e.g. Owner"></div>' +
      '<div class="form-group" style="margin:0;grid-column:1 / -1"><label>Calendar link</label><input type="text" id="bpCalendarLink" maxlength="200" placeholder="e.g. https://cal.com/acme"></div>' +
    '</div>' +
    '<div class="form-hint" style="margin-top:8px">Optional lines that are left empty simply disappear from a signature &mdash; they never print the word undefined.</div>' +
    '<div style="margin-top:14px"><button class="btn btn-primary btn-sm" data-ops="bizprof-save" onclick="saveBusinessProfile()">Save business profile</button></div>'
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
  ) + card(
    // The SIGNATURE LIBRARY's UI door (kanban t_59a1d612 / t_f88afff0). /api/signatures shipped
    // with an API and an MCP door but no console: the pane above can write ONE legacy workspace
    // signature while the library — several signatures, logo, P.S. block, per-automation and
    // per-campaign assignment — was unreachable from the screen an operator actually uses.
    '<span class="card-title">Signature library</span>' +
      '<span class="badge badge-muted" id="sigLibCount">&#8230;</span>',
    '<div class="form-hint" style="margin-bottom:12px">Reusable signatures: text, your logo, an optional P.S. (the call to action) and an optional P.P.S. (a second nudge), with merge tokens filled per recipient at send time. An automation or campaign can name its own signature; everything else uses the workspace default.</div>' +
    '<div id="sigLibRows"><div class="loading-wrap"><div class="spinner"></div> Loading signatures...</div></div>' +
    '<div id="sigLibEditor" style="margin-top:16px;padding-top:14px;border-top:1px solid var(--border)">' +
      '<div style="font-weight:600;margin-bottom:8px" id="sigLibEditorTitle">New signature</div>' +
      '<div class="form-group"><label>Name</label><input type="text" id="sigLibName" maxlength="120" placeholder="e.g. Booking desk"></div>' +
      '<div class="form-group"><label>Signature text</label><textarea id="sigLibBody" rows="6" maxlength="6000" placeholder="Dana Reed&#10;Owner, Acme Capital&#10;{{business_phone}}"></textarea>' +
        '<div class="form-hint">Tokens such as {{business_name}}, {{business_address}}, {{business_phone}} and {{sender_name}} are filled from the business profile for each recipient. A line whose token is empty disappears entirely &mdash; it never prints the word undefined.</div></div>' +
      '<div class="form-group"><label>P.S. line (optional)</label><input type="text" id="sigLibPs" maxlength="500" placeholder="P.S. Book a call: https://...">' +
        '<div class="form-hint">Links in the P.S. are rewritten per recipient, so a click can tag the contact and start the tag-driven automation.</div></div>' +
      '<div class="form-group"><label>P.P.S. line (optional)</label><input type="text" id="sigLibPss" maxlength="500" placeholder="P.P.S. If it is easier, just reply to this email.">' +
        '<div class="form-hint">Printed under the P.S. as <strong>P.P.S.</strong> &mdash; a second, softer nudge. Merge tokens work here too.</div></div>' +
      '<label style="display:flex;gap:8px;align-items:center;margin:10px 0"><input type="checkbox" id="sigLibLogo" checked> Show my workspace logo above the text</label>' +
      '<label style="display:flex;gap:8px;align-items:center;margin:10px 0"><input type="checkbox" id="sigLibDefault"> Use as the workspace default</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
        '<button class="btn btn-primary btn-sm" data-ops="siglib-save" onclick="sigLibSave()">Save signature</button>' +
        '<button class="btn btn-secondary btn-sm" data-ops="siglib-new" onclick="sigLibNew()">New / clear</button>' +
        '<button class="btn btn-secondary btn-sm" data-ops="siglib-preview" onclick="sigLibPreview()">Preview</button>' +
      '</div>' +
      '<div id="sigLibPreviewNote" class="form-hint" style="margin-top:8px"></div>' +
      '<iframe id="sigLibPreviewFrame" sandbox="" title="Signature preview" style="width:100%;max-width:560px;height:210px;border:1px solid var(--border);border-radius:12px;background:#fff;margin-top:8px"></iframe>' +
    '</div>'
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
  loadSignatureLibrary();
  loadBusinessProfile();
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
// ── SIGNATURE LIBRARY (kanban t_59a1d612) ────────────────────────────────────────────────────
// GET|POST /api/signatures, PUT|DELETE /api/signatures/:id, POST /api/signatures/:id/default and
// POST /api/signatures/preview. Every call is tenant-scoped by the JWT claim on the server; the
// screen never sends a tenant id. The four doors rule: this was the missing UI door.
let SIG_LIB = { rows: [], default_id: null };
let SIG_EDIT_ID = null;

async function loadSignatureLibrary() {
  const box = document.getElementById('sigLibRows');
  if (!box) return;
  try {
    const d = await API.get('/signatures');
    SIG_LIB = {
      rows: (d && d.signatures) || [],
      default_id: (d && d.default_id) || null,
    };
    renderSignatureLibrary();
  } catch (e) {
    box.innerHTML = '<div class="form-hint" style="color:#991b1b">Could not read the signature library: ' +
      escapeHtml((e && e.message) || String(e)) + '</div>';
  }
}

function sigLibText(s) {
  return String(s || '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
}

function renderSignatureLibrary() {
  const box = document.getElementById('sigLibRows');
  if (!box) return;
  const cnt = document.getElementById('sigLibCount');
  if (cnt) {
    cnt.textContent = SIG_LIB.rows.length + (SIG_LIB.rows.length === 1 ? ' signature' : ' signatures');
    cnt.className = 'badge ' + (SIG_LIB.rows.length ? 'badge-success' : 'badge-muted');
  }
  if (!SIG_LIB.rows.length) {
    box.innerHTML = '<div class="form-hint">No signatures yet. Build one below &mdash; the first one becomes the workspace default automatically.</div>';
    return;
  }
  box.innerHTML = SIG_LIB.rows.map(function (r) {
    const isDef = r.is_default || r.id === SIG_LIB.default_id;
    const snippet = sigLibText(r.body_html).slice(0, 110);
    const q = "'" + r.id + "'";
    return '<div data-sig-id="' + escapeHtmlAttr(r.id) + '" style="display:flex;gap:10px;align-items:flex-start;padding:10px 0;border-bottom:1px solid var(--border)">' +
        '<div style="flex:1;min-width:0">' +
          '<div style="font-weight:600">' + escapeHtml(r.name) +
            (isDef ? ' <span class="badge badge-success">default</span>' : '') +
            (r.show_logo ? ' <span class="badge badge-muted">logo</span>' : '') +
            (r.ps_text ? ' <span class="badge badge-muted">P.S.</span>' : '') +
            (r.pss_text ? ' <span class="badge badge-muted">P.P.S.</span>' : '') +
          '</div>' +
          '<div class="form-hint" style="margin:2px 0 0">' + (escapeHtml(snippet) || 'No text yet') + '</div>' +
        '</div>' +
        '<div style="display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end">' +
          '<button class="btn btn-secondary btn-sm" data-ops="siglib-edit" onclick="sigLibEdit(' + q + ')">Edit</button>' +
          (isDef ? '' : '<button class="btn btn-secondary btn-sm" onclick="sigLibDefault(' + q + ')">Make default</button>') +
          '<button class="btn btn-secondary btn-sm" onclick="sigLibDelete(' + q + ')">Delete</button>' +
        '</div>' +
      '</div>';
  }).join('');
}

function sigLibField(id) {
  return (document.getElementById(id) || {}).value || '';
}

function sigLibNew() {
  SIG_EDIT_ID = null;
  ['sigLibName', 'sigLibBody', 'sigLibPs', 'sigLibPss'].forEach(function (id) {
    const el = document.getElementById(id);
    if (el) el.value = '';
  });
  const logo = document.getElementById('sigLibLogo');
  if (logo) logo.checked = true;
  const def = document.getElementById('sigLibDefault');
  if (def) def.checked = false;
  const title = document.getElementById('sigLibEditorTitle');
  if (title) title.textContent = 'New signature';
  sigLibClearPreview();
}

function sigLibEdit(id) {
  const row = SIG_LIB.rows.find(function (r) { return r.id === id; });
  if (!row) return;
  SIG_EDIT_ID = id;
  const set = function (fid, v) { const el = document.getElementById(fid); if (el) el.value = v; };
  set('sigLibName', row.name || '');
  set('sigLibBody', row.body_html || '');
  set('sigLibPs', row.ps_text || '');
  set('sigLibPss', row.pss_text || '');
  const logo = document.getElementById('sigLibLogo');
  if (logo) logo.checked = !!row.show_logo;
  const def = document.getElementById('sigLibDefault');
  if (def) def.checked = !!(row.is_default || row.id === SIG_LIB.default_id);
  const title = document.getElementById('sigLibEditorTitle');
  if (title) title.textContent = 'Editing: ' + (row.name || 'signature');
  sigLibClearPreview();
  const ed = document.getElementById('sigLibEditor');
  if (ed && ed.scrollIntoView) ed.scrollIntoView({ block: 'nearest' });
}

function sigLibClearPreview() {
  const note = document.getElementById('sigLibPreviewNote');
  if (note) note.textContent = '';
  const frame = document.getElementById('sigLibPreviewFrame');
  if (frame) frame.srcdoc = '';
}

async function sigLibSave() {
  const name = sigLibField('sigLibName').trim();
  if (!name) { toast('Give the signature a name so it can be chosen later.', 'error'); return; }
  const payload = {
    name: name,
    body_html: sigLibField('sigLibBody').trim(),
    ps_text: sigLibField('sigLibPs').trim(),
    pss_text: sigLibField('sigLibPss').trim(),
    show_logo: !!(document.getElementById('sigLibLogo') || {}).checked,
    is_default: !!(document.getElementById('sigLibDefault') || {}).checked,
  };
  try {
    const d = SIG_EDIT_ID
      ? await API.call('PUT', '/signatures/' + SIG_EDIT_ID, payload)
      : await API.post('/signatures', payload);
    toast((d && d.detail) || (SIG_EDIT_ID ? 'Signature saved' : 'Signature created'), 'success');
    sigLibNew();
    if (d && d.id) SIG_EDIT_ID = null;
    loadSignatureLibrary();
  } catch (e) {
    toast('Signature not saved: ' + ((e && e.message) || e), 'error');
  }
}

async function sigLibDefault(id) {
  try {
    const d = await API.post('/signatures/' + id + '/default', {});
    toast((d && d.detail) || 'That signature is now the workspace default', 'success');
    loadSignatureLibrary();
  } catch (e) { toast('Could not set the default: ' + ((e && e.message) || e), 'error'); }
}

async function sigLibDelete(id) {
  const row = SIG_LIB.rows.find(function (r) { return r.id === id; });
  const label = (row && row.name) || 'this signature';
  if (!confirm('Delete ' + label + '? A message already sent keeps what it carried — only future sends change.')) return;
  try {
    const d = await API.del('/signatures/' + id);
    toast((d && d.detail) || 'Signature deleted', 'success');
    if (SIG_EDIT_ID === id) sigLibNew();
    loadSignatureLibrary();
  } catch (e) { toast('Could not delete: ' + ((e && e.message) || e), 'error'); }
}

// POST /api/signatures/preview renders the DRAFT through the same merge-token renderer the send
// path uses, so the tokens on screen are the tokens a recipient gets — including which ones could
// not be filled from the business profile.
async function sigLibPreview() {
  const note = document.getElementById('sigLibPreviewNote');
  const frame = document.getElementById('sigLibPreviewFrame');
  const payload = {
    body_html: sigLibField('sigLibBody'),
    ps_text: sigLibField('sigLibPs'),
    pss_text: sigLibField('sigLibPss'),
    show_logo: !!(document.getElementById('sigLibLogo') || {}).checked,
  };
  if (SIG_EDIT_ID && !payload.body_html.trim()) payload.id = SIG_EDIT_ID;
  try {
    const d = await API.post('/signatures/preview', payload);
    if (frame) frame.srcdoc = '<!doctype html><meta charset="utf-8">' +
      '<body style="margin:0;padding:14px;background:#fff;font:13.5px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' +
      (d.html || ('<pre style="white-space:pre-wrap;margin:0">' + escapeHtml(d.text || '') + '</pre>')) + '</body>';
    if (note) {
      const miss = (d.unresolved && d.unresolved.length)
        ? ' Not filled: ' + d.unresolved.join(', ') + ' — add it to the business profile above.'
        : '';
      note.textContent = 'Rendered with your business profile' + miss;
      note.style.color = (d.unresolved && d.unresolved.length) ? '#92400e' : '#166534';
    }
  } catch (e) {
    if (note) { note.textContent = 'Could not render the preview: ' + ((e && e.message) || e); note.style.color = '#991b1b'; }
  }
}

// ── Business profile (kanban t_59a1d612 / t_f88afff0) ─────────────────────────────────────────────
// GET|PUT /api/business-profile. The ONE record every {{business.*}} / {{sender.*}} token reads, so
// the screen that edits it is what makes the merge tokens fillable by a human instead of by curl.
async function loadBusinessProfile() {
  const badge = document.getElementById('bizProfBadge');
  const notice = document.getElementById('bizProfNotice');
  try {
    const d = await API.get('/business-profile');
    const p = (d && d.profile) || {};
    const set = (id, v) => { const el = document.getElementById(id); if (el) el.value = v || ''; };
    set('bpTradingName', p.trading_name);
    set('bpLegalName', p.legal_name);
    set('bpPhone', p.phone);
    set('bpWebsite', p.website);
    set('bpAddr1', p.address_line1);
    set('bpAddr2', p.address_line2);
    set('bpCity', p.city);
    set('bpRegion', p.region);
    set('bpPostal', p.postal_code);
    set('bpCountry', p.country);
    set('bpSupportEmail', p.support_email);
    set('bpReviewLink', p.review_link);
    set('bpSenderName', p.sender_name);
    set('bpSenderTitle', p.sender_title);
    set('bpCalendarLink', p.calendar_link);
    const missing = (d && d.missing_required) || [];
    if (badge) {
      badge.textContent = missing.length ? (missing.length + ' required missing') : 'complete';
      badge.className = 'badge ' + (missing.length ? 'badge-muted' : 'badge-success');
    }
    if (notice) {
      notice.style.color = '';
      notice.textContent = (d && d.note) || '';
    }
  } catch (e) {
    if (badge) { badge.textContent = 'unreadable'; badge.className = 'badge badge-muted'; }
    if (notice) {
      notice.style.color = '#991b1b';
      notice.textContent = 'Could not read the business profile, so the fields below may be blank. Reload the page before saving \u2014 nothing has been changed.';
    }
  }
}

async function saveBusinessProfile() {
  const val = (id) => { const el = document.getElementById(id); return el ? el.value.trim() : ''; };
  const payload = {
    trading_name: val('bpTradingName'),
    legal_name: val('bpLegalName'),
    phone: val('bpPhone'),
    website: val('bpWebsite'),
    address_line1: val('bpAddr1'),
    address_line2: val('bpAddr2'),
    city: val('bpCity'),
    region: val('bpRegion'),
    postal_code: val('bpPostal'),
    country: val('bpCountry'),
    support_email: val('bpSupportEmail'),
    review_link: val('bpReviewLink'),
    sender_name: val('bpSenderName'),
    sender_title: val('bpSenderTitle'),
    calendar_link: val('bpCalendarLink')
  };
  try {
    await API.call('PUT', '/business-profile', payload);
    toast('Business profile saved \u2014 every message that uses these tokens now shows the new details', 'success');
    await loadBusinessProfile();
  } catch (e) {
    toast('Business profile not saved: ' + ((e && e.message) || e), 'error');
  }
}

TAB_RENDERERS['email-branding'] = () => {
    return pageHeader('Email Branding', 'Your logo and name on the transactional email sent for your account') +
    '<div id="brandPane" data-ops="email-branding-pane"><div class="loading-wrap"><div class="spinner"></div> Loading branding...</div></div>';
  };

TAB_LOADERS['email-branding'] = async () => { await loadBrandingTab(); };
