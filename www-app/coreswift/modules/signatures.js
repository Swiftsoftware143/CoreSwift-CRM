/* CoreSwift console module: signatures + business profile (kanban t_f88afff0)
 *
 * TWO screens, one source of truth:
 *   • Business Profile — ONE record per workspace (name, address, phone, website, support email,
 *     sender, calendar/review links, socials, logo). Every merge token reads it: change the phone
 *     here and the inbox signature, every automation message and every broadcast print the new one.
 *   • Signatures — a LIBRARY of named signatures (text + optional logo + optional PS, merge tokens
 *     allowed). One is the workspace default (inbox + broadcasts); an automation or a broadcast can
 *     pick its own, and the resolution order is automation → broadcast → default → none.
 *
 * Nothing here writes a signature into a draft: the block is appended at SEND time.
 */

var BIZP = { data: null, busy: false };
var SIGS = { rows: [], defaultId: null, tokens: [], editing: null, busy: false, previewTimer: null };

function bpErr(msg) {
  return '<div class="card"><div class="card-body"><p style="color:var(--error,#e5484d);margin:0">' +
    escapeHtml(msg || 'That did not work just now. Nothing was changed — try again.') + '</p></div></div>';
}

// ── BUSINESS PROFILE ──────────────────────────────────────────────────────────────────────────
function bpShell() {
  return pageHeader('Business Profile',
    'The one record for your company: signatures, emails, broadcasts and automations all read it',
    '<button class="btn btn-secondary btn-sm" data-ops="bp-reload" onclick="bpLoad()">Refresh</button>') +
    '<div id="bpWrap"><div class="loading-wrap"><div class="spinner"></div> Loading your business details...</div></div>' +
    // "What kind of business is this?" in Settings (kanban t_57952d51): the industry-pack picker,
    // preview and load — the same panel as the Industries tab, mounted here so it lives in settings.
    '<div id="industryPackSettings" style="margin-top:18px"></div>';
}

function bpField(id, label, value, hint, type) {
  return '<div class="form-group" style="margin-bottom:12px">' +
    '<label for="' + id + '">' + escapeHtml(label) + '</label>' +
    '<input id="' + id + '" data-ops="bp-' + id + '" type="' + (type || 'text') + '" value="' + escapeHtmlAttr(value || '') + '">' +
    (hint ? '<p class="form-hint" style="margin:2px 0 0">' + escapeHtml(hint) + '</p>' : '') +
    '</div>';
}

async function bpLoad() {
  var wrap = document.getElementById('bpWrap');
  if (!wrap) return;
  try {
    BIZP.data = await API.get('/business-profile');
  } catch (e) {
    wrap.innerHTML = bpErr('We could not load your business details just now. ' + (e && e.message ? e.message : ''));
    return;
  }
  bpRender();
  if (typeof loadIndustryPackSettings === 'function') loadIndustryPackSettings();
}

function bpRender() {
  var wrap = document.getElementById('bpWrap');
  if (!wrap || !BIZP.data) return;
  var d = BIZP.data, p = d.profile || {}, socials = p.socials || {};
  // REQUIRED blocks onboarding; OPTIONAL never does (David, 2026-12-08: "onboarding must not become
  // a form nobody finishes"). An optional token renders empty and its signature line is dropped.
  var req = d.missing_required || [];
  var opt = d.missing_optional || [];

  var h = '';
  if (req.length) {
    h += '<div class="card" style="border-left:3px solid var(--warning,#f59e0b)"><div class="card-body" data-ops="bp-missing">' +
      '<strong>Required, still to fill in:</strong> ' + escapeHtml(req.join(' · ')) +
      '<p class="form-hint" style="margin:6px 0 0">These are the details a business cannot trade or be verified without. Everything below them is optional.</p>' +
      '</div></div>';
  } else {
    h += '<div class="card" style="border-left:3px solid var(--success,#10b981)"><div class="card-body" data-ops="bp-missing">' +
      '<strong>Every required detail is filled in.</strong> Signatures, emails, broadcasts and automations all use these values.</div></div>';
  }
  if (opt.length) {
    h += '<div class="card"><div class="card-body" data-ops="bp-optional"><strong style="font-weight:600">Optional — add later:</strong> ' +
      escapeHtml(opt.join(' · ')) +
      '<p class="form-hint" style="margin:6px 0 0">Nothing here blocks anything. A signature line that uses an empty field is simply left out of the message.</p>' +
      '</div></div>';
  }

  // Logo
  h += '<div class="card" style="margin-bottom:16px"><div class="card-header">Logo</div><div class="card-body">' +
    '<p class="form-hint" style="margin-top:0">One logo per workspace. It is drawn in your booking page, your portal and every signature that shows an image. It travels inside each email, so changing it never breaks a message already sent.</p>' +
    '<div style="display:flex;gap:14px;align-items:center;flex-wrap:wrap">' +
    (p.logo_url
      ? '<img id="bpLogoPrev" src="' + escapeHtmlAttr(p.logo_url) + '" alt="Your logo" style="height:56px;max-width:220px;object-fit:contain;background:rgba(128,128,128,.12);border-radius:8px;padding:6px">'
      : '<div id="bpLogoPrev" style="height:56px;min-width:140px;display:flex;align-items:center;justify-content:center;border:1px dashed var(--border,#444);border-radius:8px;color:var(--text-muted);font-size:12px">No logo yet</div>') +
    '<label class="btn btn-secondary btn-sm" style="cursor:pointer;margin:0">Upload image' +
    '<input type="file" id="bpLogoFile" accept="image/png,image/jpeg,image/webp,image/svg+xml" style="display:none" onchange="bpUploadLogo(this)"></label>' +
    (p.logo_url ? '<button class="btn btn-ghost btn-sm" onclick="bpRemoveLogo()">Remove logo</button>' : '') +
    '</div><div id="bpLogoOut" style="margin-top:8px"></div></div></div>';

  // Identity
  h += '<div class="card" style="margin-bottom:16px"><div class="card-header">Your business</div><div class="card-body">' +
    bpField('bpTradingName', 'Business name', p.trading_name, 'What clients see — e.g. Giraudy Capital.') +
    bpField('bpLegalName', 'Legal name', p.legal_name, 'Only used where a legal name is required, e.g. invoices.') +
    bpField('bpPhone', 'Phone', p.phone, 'Change it here once and every signature, email and broadcast shows the new number.') +
    bpField('bpWebsite', 'Website', p.website, 'Full address, e.g. https://example.com') +
    bpField('bpSupportEmail', 'Support email', p.support_email, 'Where client replies should go.', 'email') +
    '</div></div>';

  // Address
  h += '<div class="card" style="margin-bottom:16px"><div class="card-header">Address</div><div class="card-body">' +
    '<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:0 14px">' +
    bpField('bpAddressLine1', 'Street', p.address_line1) +
    bpField('bpAddressLine2', 'Street line 2', p.address_line2) +
    bpField('bpCity', 'City', p.city) +
    bpField('bpRegion', 'State / region', p.region) +
    bpField('bpPostalCode', 'Postal code', p.postal_code) +
    bpField('bpCountry', 'Country', p.country) +
    '</div></div></div>';

  // Sender + links
  h += '<div class="card" style="margin-bottom:16px"><div class="card-header">Who signs your mail</div><div class="card-body">' +
    bpField('bpSenderName', 'Sender name', p.sender_name, 'The person a client is writing back to.') +
    bpField('bpSenderTitle', 'Sender title', p.sender_title, 'e.g. Managing Partner') +
    bpField('bpCalendarLink', 'Calendar link', p.calendar_link, 'Used by {{business.calendar_link}} in a signature.') +
    bpField('bpReviewLink', 'Review link', p.review_link, 'Used by {{business.review_link}} — the "leave us a review" line.') +
    '</div></div>';

  // Socials
  h += '<div class="card" style="margin-bottom:16px"><div class="card-header">Social profiles</div><div class="card-body">' +
    bpField('bpFacebook', 'Facebook', socials.facebook) +
    bpField('bpInstagram', 'Instagram', socials.instagram) +
    bpField('bpLinkedin', 'LinkedIn', socials.linkedin) +
    bpField('bpX', 'X / Twitter', socials.x) +
    bpField('bpYoutube', 'YouTube', socials.youtube) +
    bpField('bpTiktok', 'TikTok', socials.tiktok) +
    bpField('bpGoogleBusiness', 'Google Business profile', socials.google_business, 'The public profile link — used by {{business.google_business}} and by review requests.') +
    '</div></div>';

  h += '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
    '<button class="btn btn-primary" data-ops="bp-save" onclick="bpSave()">Save business profile</button>' +
    '<span id="bpSaveNote" class="form-hint" style="margin:0"></span></div>';

  wrap.innerHTML = h;
}

function bpVal(id) {
  var el = document.getElementById(id);
  return el ? el.value.trim() : '';
}

async function bpSave() {
  if (BIZP.busy) return;
  BIZP.busy = true;
  var note = document.getElementById('bpSaveNote');
  if (note) note.textContent = 'Saving…';
  var body = {
    trading_name: bpVal('bpTradingName'),
    legal_name: bpVal('bpLegalName'),
    phone: bpVal('bpPhone'),
    website: bpVal('bpWebsite'),
    support_email: bpVal('bpSupportEmail'),
    address_line1: bpVal('bpAddressLine1'),
    address_line2: bpVal('bpAddressLine2'),
    city: bpVal('bpCity'),
    region: bpVal('bpRegion'),
    postal_code: bpVal('bpPostalCode'),
    country: bpVal('bpCountry'),
    sender_name: bpVal('bpSenderName'),
    sender_title: bpVal('bpSenderTitle'),
    calendar_link: bpVal('bpCalendarLink'),
    review_link: bpVal('bpReviewLink'),
    socials: {
      facebook: bpVal('bpFacebook'), instagram: bpVal('bpInstagram'), linkedin: bpVal('bpLinkedin'),
      x: bpVal('bpX'), youtube: bpVal('bpYoutube'),
      tiktok: bpVal('bpTiktok'), google_business: bpVal('bpGoogleBusiness')
    }
  };
  try {
    await API.put('/business-profile', body);
    toast('Business profile saved', 'success');
    await bpLoad();
  } catch (e) {
    if (note) note.textContent = '';
    toast('Could not save: ' + (e && e.message ? e.message : e), 'error');
  } finally {
    BIZP.busy = false;
  }
}

async function bpUploadLogo(input) {
  var out = document.getElementById('bpLogoOut');
  var file = input && input.files && input.files[0];
  if (!file) return;
  if (out) out.innerHTML = '<span class="form-hint">Uploading…</span>';
  var fd = new FormData();
  fd.append('file', file, file.name || 'logo');
  try {
    var res = await fetch('/api/account/branding/logo', {
      method: 'POST',
      headers: { 'Authorization': 'Bearer ' + STATE.token },
      body: fd
    });
    if (!res.ok) {
      var detail = '';
      try { var j = await res.json(); detail = (j && (j.message || j.error)) || ''; } catch (_) {}
      throw new Error(detail || ('HTTP ' + res.status));
    }
    toast('Logo uploaded — signatures that show a logo use it now', 'success');
    await bpLoad();
  } catch (e) {
    if (out) out.innerHTML = '<span style="color:var(--error,#e5484d)">Could not upload that image: ' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function bpRemoveLogo() {
  if (typeof confirmThen === 'function' ? !confirmThen('Remove the workspace logo? Signatures that show a logo will print without one from now on.') : !confirm('Remove the workspace logo?')) return;
  try {
    var res = await fetch('/api/account/branding/logo', {
      method: 'DELETE',
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (!res.ok) throw new Error('HTTP ' + res.status);
    toast('Logo removed', 'success');
    await bpLoad();
  } catch (e) {
    toast('Could not remove the logo: ' + e.message, 'error');
  }
}

// ── SIGNATURES ────────────────────────────────────────────────────────────────────────────────
function sigShell() {
  return pageHeader('Signatures',
    'Write a signature once, then use it in the inbox, in a broadcast, or on a single automation',
    '<button class="btn btn-primary btn-sm" data-ops="sig-new" onclick="sigNew()">New signature</button>') +
    '<div id="sigWrap"><div class="loading-wrap"><div class="spinner"></div> Loading your signatures...</div></div>' +
    '<div id="sigEditor"></div>';
}

async function sigLoad() {
  var wrap = document.getElementById('sigWrap');
  if (!wrap) return;
  try {
    var d = await API.get('/signatures');
    SIGS.rows = (d && d.signatures) || [];
    SIGS.defaultId = d && d.default_id;
    SIGS.tokens = (d && d.tokens) || [];
  } catch (e) {
    wrap.innerHTML = bpErr('We could not load your signatures just now. ' + (e && e.message ? e.message : ''));
    return;
  }
  sigRenderList();
}

function sigTokenChips(targetId) {
  if (!SIGS.tokens.length) return '';
  var groups = {};
  SIGS.tokens.forEach(function (t) { (groups[t.group] = groups[t.group] || []).push(t); });
  var keys = Object.keys(groups);
  var h = '<details style="margin-top:8px"><summary style="cursor:pointer;font-size:.82rem;color:var(--text-secondary)">Merge fields — click to insert</summary><div style="margin-top:8px;display:flex;flex-direction:column;gap:8px">';
  keys.forEach(function (g) {
    h += '<div><div style="font-size:.72rem;text-transform:uppercase;letter-spacing:.04em;color:var(--text-muted);margin-bottom:4px">' + escapeHtml(g) + '</div><div style="display:flex;flex-wrap:wrap;gap:6px">';
    groups[g].forEach(function (t) {
      h += '<button type="button" class="btn btn-ghost btn-xs" title="' + escapeHtmlAttr(t.label + ' — e.g. ' + t.example) + '" data-ops="sig-token-' + t.token + '" onclick="sigInsert(\'' + escapeHtmlAttr(targetId) + '\',\'' + escapeHtmlAttr(t.token) + '\')">{{' + escapeHtml(t.token) + '}}</button>';
    });
    h += '</div></div>';
  });
  h += '</div></details>';
  return h;
}

function sigInsert(targetId, token) {
  var el = document.getElementById(targetId);
  if (!el) return;
  var text = '{{' + token + '}}';
  var start = el.selectionStart || 0, end = el.selectionEnd || 0;
  el.value = el.value.slice(0, start) + text + el.value.slice(end);
  el.selectionStart = el.selectionEnd = start + text.length;
  el.focus();
  sigSchedulePreview();
}

function sigRenderList() {
  var wrap = document.getElementById('sigWrap');
  if (!wrap) return;
  var h = '';
  if (!SIGS.rows.length) {
    h = '<div class="card"><div class="card-body" data-ops="sig-empty"><p style="margin:0;color:var(--text-secondary)">No signatures yet. Press <strong>New signature</strong> — the first one becomes your workspace default and is added to every message you send from here.</p></div></div>';
  } else {
    h = '<div class="card" style="margin-bottom:16px"><div class="card-header">Your signatures</div><div class="card-body"><div style="display:flex;flex-direction:column;gap:10px">';
    SIGS.rows.forEach(function (s) {
      h += '<div data-ops="sig-row" data-sig-id="' + escapeHtmlAttr(s.id) + '" style="display:flex;gap:10px;align-items:center;justify-content:space-between;flex-wrap:wrap;border:1px solid var(--border,#333);border-radius:10px;padding:10px 12px">' +
        '<div><strong>' + escapeHtml(s.name) + '</strong> ' +
        (s.id === SIGS.defaultId ? '<span class="badge badge-primary">Default — inbox &amp; broadcasts</span>' : '') +
        '<div class="form-hint" style="margin:2px 0 0">' +
        (s.show_logo ? 'Logo · ' : '') + (s.ps_text ? 'P.S. line · ' : '') + (s.pss_text ? 'P.P.S. line · ' : '') +
        escapeHtml(String((s.body_html || '').replace(/<[^>]*>/g, ' ').trim().slice(0, 90) || 'no text')) + '…</div></div>' +
        '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<button class="btn btn-secondary btn-xs" onclick="sigEdit(\'' + escapeHtmlAttr(s.id) + '\')">Edit</button>' +
        (s.id === SIGS.defaultId ? '' : '<button class="btn btn-ghost btn-xs" onclick="sigMakeDefault(\'' + escapeHtmlAttr(s.id) + '\')">Make default</button>') +
        '<button class="btn btn-ghost btn-xs" onclick="sigDelete(\'' + escapeHtmlAttr(s.id) + '\')">Delete</button>' +
        '</div></div>';
    });
    h += '</div></div></div>';
  }
  h += '<div class="card"><div class="card-body" style="font-size:.82rem;color:var(--text-secondary)">' +
    '<strong>Which signature a message gets:</strong> an automation\'s own choice first, then the broadcast\'s choice, then this workspace default, then none. ' +
    'The block is added as the message is sent — changing a signature never rewrites a message already written.' +
    '</div></div>';
  wrap.innerHTML = h;
}

function sigFind(id) {
  var hit = null;
  SIGS.rows.forEach(function (s) { if (s.id === id) hit = s; });
  return hit;
}

function sigNew() {
  SIGS.editing = { id: null, name: '', body_html: '', ps_text: '', pss_text: '', show_logo: true, is_default: !SIGS.rows.length };
  sigRenderEditor();
}

function sigEdit(id) {
  var s = sigFind(id);
  if (!s) return;
  SIGS.editing = { id: s.id, name: s.name, body_html: s.body_html, ps_text: s.ps_text, pss_text: s.pss_text || '', show_logo: !!s.show_logo, is_default: s.id === SIGS.defaultId };
  sigRenderEditor();
}

function sigRenderEditor() {
  var host = document.getElementById('sigEditor');
  if (!host || !SIGS.editing) return;
  var e = SIGS.editing;
  var h = '<div class="card" id="sigEditCard" style="margin-top:16px"><div class="card-header">' +
    (e.id ? 'Edit signature' : 'New signature') + '</div><div class="card-body">' +
    '<div class="form-group" style="margin-bottom:10px"><label for="sigName">Name</label>' +
    '<input id="sigName" data-ops="sig-name" value="' + escapeHtmlAttr(e.name) + '" placeholder="e.g. David — sales, or Support team" oninput="sigCapture()">' +
    '<p class="form-hint" style="margin:2px 0 0">An automation picks a signature by this name, so make it recognisable.</p></div>' +
    '<div class="form-group" style="margin-bottom:10px"><label for="sigBody">Signature text</label>' +
    '<textarea id="sigBody" data-ops="sig-body" rows="5" placeholder="David Giraudy&#10;Managing Partner, {{business.name}}&#10;{{business.phone}} · {{business.website}}" oninput="sigCapture()">' + escapeHtml(e.body_html || '') + '</textarea>' +
    '<p class="form-hint" style="margin:2px 0 0">Merge fields fill themselves from your Business Profile and the contact — a typed phone number is wrong the moment the profile changes.</p>' +
    sigTokenChips('sigBody') + '</div>' +
    '<div class="form-group" style="margin-bottom:10px"><label for="sigPs">P.S. line (marketing, optional)</label>' +
    '<textarea id="sigPs" data-ops="sig-ps" rows="2" placeholder="P.S. Book a 15-minute call — {{business.calendar_link}}" oninput="sigCapture()">' + escapeHtml(e.ps_text || '') + '</textarea>' +
    '<p class="form-hint" style="margin:2px 0 0">Printed under the signature as <strong>P.S.</strong> — the one line people read after the message.</p>' +
    sigTokenChips('sigPs') + '</div>' +
    '<div class="form-group" style="margin-bottom:10px"><label for="sigPss">P.P.S. line (second nudge, optional)</label>' +
    '<textarea id="sigPss" data-ops="sig-pps" rows="2" placeholder="P.P.S. If it is easier, just reply to this email — {{business.calendar_link}}" oninput="sigCapture()">' + escapeHtml(e.pss_text || '') + '</textarea>' +
    '<p class="form-hint" style="margin:2px 0 0">Printed under the P.S. as <strong>P.P.S.</strong> — a second, softer nudge. Merge fields work here too.</p>' +
    sigTokenChips('sigPss') + '</div>' +
    '<label style="display:flex;gap:8px;align-items:center;font-size:.85rem;margin:6px 0 12px"><input type="checkbox" id="sigShowLogo" data-ops="sig-logo"' + (e.show_logo ? ' checked' : '') + ' onchange="sigCapture()"> Show the workspace logo above the text</label>' +
    '<label style="display:flex;gap:8px;align-items:center;font-size:.85rem;margin:0 0 12px"><input type="checkbox" id="sigDefault" data-ops="sig-default"' + (e.is_default ? ' checked' : '') + '> Use this as the workspace default (inbox and broadcasts)</label>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">' +
    '<button class="btn btn-primary" data-ops="sig-save" onclick="sigSave()">Save signature</button>' +
    '<button class="btn btn-ghost" onclick="sigCancel()">Cancel</button>' +
    '<span id="sigSaveNote" class="form-hint" style="margin:0"></span></div>' +
    '<div style="margin-top:16px"><div class="form-hint" style="margin-bottom:6px">Live preview — exactly what a recipient sees:</div>' +
    '<iframe id="sigPreview" data-ops="sig-preview" sandbox="" style="width:100%;height:240px;border:1px solid var(--border,#333);border-radius:10px;background:#fff"></iframe>' +
    '<div id="sigUnresolved" class="form-hint" style="margin-top:6px"></div></div>' +
    '</div></div>';
  host.innerHTML = h;
  sigSchedulePreview();
}

function sigCapture() {
  var e = SIGS.editing;
  if (!e) return;
  var n = document.getElementById('sigName'), b = document.getElementById('sigBody'), p = document.getElementById('sigPs'), q = document.getElementById('sigPss'), l = document.getElementById('sigShowLogo'), d = document.getElementById('sigDefault');
  if (n) e.name = n.value;
  if (b) e.body_html = b.value;
  if (p) e.ps_text = p.value;
  if (q) e.pss_text = q.value;
  if (l) e.show_logo = l.checked;
  if (d) e.is_default = d.checked;
  sigSchedulePreview();
}

function sigSchedulePreview() {
  if (SIGS.previewTimer) clearTimeout(SIGS.previewTimer);
  SIGS.previewTimer = setTimeout(sigPreview, 350);
}

async function sigPreview() {
  sigCapture();
  var e = SIGS.editing;
  var frame = document.getElementById('sigPreview');
  if (!e || !frame) return;
  try {
    var d = await API.post('/signatures/preview', {
      body_html: e.body_html || '', ps_text: e.ps_text || '', pss_text: e.pss_text || '', show_logo: !!e.show_logo
    });
    frame.srcdoc = '<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head><body style="margin:14px;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif">' +
      (d.html || '<p style="color:#6b7280;font-size:13px">Nothing to show yet — type the signature text above.</p>') + '</body></html>';
    var u = document.getElementById('sigUnresolved');
    if (u) {
      u.innerHTML = (d.unresolved && d.unresolved.length)
        ? '<span style="color:var(--warning,#f59e0b)">These merge fields have no value yet and print nothing: ' + escapeHtml(d.unresolved.join(', ')) + '</span>'
        : (d.note ? escapeHtml(d.note) : '');
    }
  } catch (err) {
    frame.srcdoc = '<body style="font:13px system-ui;color:#b91c1c;margin:14px">Preview failed: ' + escapeHtml(err && err.message ? err.message : String(err)) + '</body>';
  }
}

async function sigSave() {
  if (SIGS.busy) return;
  sigCapture();
  var e = SIGS.editing;
  var note = document.getElementById('sigSaveNote');
  if (!e) return;
  if (!e.name || !e.name.trim()) { toast('Give this signature a name first', 'error'); return; }
  SIGS.busy = true;
  if (note) note.textContent = 'Saving…';
  var body = { name: e.name, body_html: e.body_html, ps_text: e.ps_text, pss_text: e.pss_text || '', show_logo: !!e.show_logo, is_default: !!e.is_default };
  try {
    if (e.id) await API.put('/signatures/' + e.id, body);
    else await API.post('/signatures', body);
    toast('Signature saved', 'success');
    SIGS.editing = null;
    document.getElementById('sigEditor').innerHTML = '';
    await sigLoad();
  } catch (err) {
    if (note) note.textContent = '';
    toast('Could not save: ' + (err && err.message ? err.message : err), 'error');
  } finally {
    SIGS.busy = false;
  }
}

function sigCancel() {
  SIGS.editing = null;
  var host = document.getElementById('sigEditor');
  if (host) host.innerHTML = '';
}

async function sigMakeDefault(id) {
  try {
    await API.post('/signatures/' + id + '/default', {});
    toast('This is now your workspace default', 'success');
    await sigLoad();
  } catch (e) {
    toast('Could not set the default: ' + e.message, 'error');
  }
}

async function sigDelete(id) {
  var s = sigFind(id);
  var name = s ? s.name : 'this signature';
  var ask = typeof confirmThen === 'function'
    ? confirmThen('Delete "' + name + '"? Anything that used it falls back to the workspace default.')
    : confirm('Delete "' + name + '"?');
  if (!ask) return;
  try {
    await API.del('/signatures/' + id);
    toast('Signature deleted', 'success');
    if (SIGS.editing && SIGS.editing.id === id) sigCancel();
    await sigLoad();
  } catch (e) {
    toast('Could not delete: ' + e.message, 'error');
  }
}

TAB_RENDERERS['business-profile'] = bpShell;
TAB_LOADERS['business-profile'] = bpLoad;
TAB_RENDERERS['signatures'] = sigShell;
TAB_LOADERS['signatures'] = sigLoad;
