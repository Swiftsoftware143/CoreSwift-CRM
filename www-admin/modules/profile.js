/* CoreSwift ADMIN console module: profile
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── Impersonation: the way in, and the way back out ─────────────────────────────────────────────
// POST /api/admin/impersonate mints a 15-minute token scoped to a tenant (the `aid` claim), and
// POST /api/admin/stop-impersonation ends it server-side. Until now NOTHING in this console called
// either one: the routes were reachable with curl, but a platform operator had no control to enter a
// customer's workspace from the panel — and no way OUT existed at all, so the minted token simply
// replaced the operator's own with no copy kept and anyone who did it by hand was stranded in the
// tenant's session. Both halves live here: the operator's own token is kept under its own key, a red
// banner names the workspace being viewed, and Stop puts the operator's session back exactly as it was.
//
// The workspace is named from the row that was clicked, NOT from /api/auth/me: an impersonation token
// keeps the operator as its SUBJECT (only `aid` moves), so /auth/me keeps answering the operator's own
// account while every data route answers the tenant's. Measured live 2026-10-18 — under an
// impersonation token /api/auth/me returned the OPERATOR's account_id while /api/dashboard/stats
// returned the target's counts — which is exactly why the name travels on the banner.
const IMP_ORIG_KEY = 'crm_imp_original';
const IMP_NAME_KEY = 'crm_imp_name';

// ==== PROFILE (name / company / picture / password) ==========================================
// GET /api/profile carries the caller's OWN record: name, company, the picture URL and the REAL
// plan_name. Filled by the loader (TAB_LOADERS['profile']) because the renderer runs before its
// HTML is in the document.
async function loadProfileTab() {
  const el = document.getElementById('profileWrap');
  if (!el) return;
  let p;
  try { p = await API.get('/profile'); }
  catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><p style="color:var(--error)">Could not load your profile: ' + escapeHtml(e.message) + '</p></div></div>';
    return;
  }
  // Keep the header chip and the local cache in step with the record we just read.
  STATE.user = Object.assign({}, STATE.user, {
    name: p.name, email: p.email, role: p.role, company: p.company || '', avatar_url: p.avatar_url || ''
  });
  localStorage.setItem('crm_user', JSON.stringify(STATE.user));
  paintAvatar();
  const plan = p.plan_name || STATE.planName || '';
  el.innerHTML =
    card('Profile picture',
      '<div style="display:flex;align-items:center;gap:16px;flex-wrap:wrap">' +
        '<img id="avatarImg" alt="Your profile picture" style="width:72px;height:72px;border-radius:50%;object-fit:cover;background:var(--bg-secondary);display:' + (p.avatar_url ? '' : 'none') + '"' + (p.avatar_url ? ' src="' + escapeHtmlAttr(p.avatar_url) + '"' : '') + '>' +
        '<div><input type="file" id="avatarInput" accept="image/png,image/jpeg,image/gif,image/webp" onchange="uploadAvatar(this)">' +
        // The REMOVAL twin of the upload (kanban t_d6991cd1). This console carries the SAME picture
        // card as the workspace SPA and had the same gap: the upload upserts, so an operator could
        // replace their photo but never get their initials back. Offered only while a picture
        // exists; paintAvatar() keeps it in step after an upload and after a removal.
        '<button type="button" class="btn btn-secondary" id="avatarRemove" data-ops="profile-avatar-remove" onclick="removeAvatar()" style="margin-left:8px;' + (p.avatar_url ? '' : 'display:none;') + '">Remove picture</button>' +
        '<p class="form-hint" style="margin-top:6px">PNG, JPEG, GIF or WebP, up to 2 MB. Shown in the header and on this page.</p></div>' +
      '</div>', '') +
    '<br>' +
    card('Profile Information',
      '<div class="form-group"><label>Name</label><input type="text" id="profileName" maxlength="100" value="' + escapeHtmlAttr(p.name || '') + '"></div>' +
      '<div class="form-group"><label>Username</label><input type="text" id="profileUsername" maxlength="100" value="' + escapeHtmlAttr(p.username || '') + '"> <span class="form-hint">Optional &mdash; shown next to your activity. Clear it to remove it.</span></div>' +
      '<div class="form-group"><label>Company</label><input type="text" id="profileCompany" maxlength="255" value="' + escapeHtmlAttr(p.company || '') + '"> <span class="form-hint">Optional — clear it to remove the company.</span></div>' +
      '<div class="form-group"><label>Email</label><input type="email" value="' + escapeHtmlAttr(p.email) + '" disabled style="opacity:.6"> <span class="form-hint">This is the address you sign in with &mdash; change it in <strong>Sign-in email</strong> directly below.</span></div>' +
      '<div class="form-group"><label>Level</label><input type="text" value="' + escapeHtmlAttr(plan || '—') + '" disabled style="opacity:.6"> <span class="form-hint">Your plan</span></div>',
      '<button class="btn btn-primary" data-ops="profile-save" onclick="saveProfile()">Save Changes</button>') +
    '<br>' +
    // The sign-in address, changeable here too (kanban t_bd31809e). An operator's own row is a `users`
    // row like any other, and the sentence above this card used to say the address could not change —
    // true only until the two auth arms shipped. The card ASKS: the app mails a confirmation link to
    // the NEW address and nothing moves until it is opened.
    card('Sign-in email',
      '<p style="color:var(--text-secondary);margin:0 0 10px">You sign in with <strong>' + escapeHtmlAttr(p.email) + '</strong>. To move it to another address we email a confirmation link to the <strong>new</strong> address. Nothing changes until you open that link &mdash; your current address keeps working, and so does your password.</p>' +
      '<div class="form-group"><label>New email address</label><input type="email" id="newSignInEmail" autocomplete="email" placeholder="you@yourcompany.com"> <span class="form-hint">The link works once and expires in 2 hours.</span></div>',
      '<button class="btn btn-primary" data-ops="profile-email-change" onclick="requestEmailChange()">Send confirmation link</button>') +
    '<br>' +
    card('Change Password',
      '<div class="form-group"><label>Current Password</label><input type="password" id="currentPw" autocomplete="current-password"> <span class="form-hint">Required — proves it is really you.</span></div>' +
      '<div class="form-group"><label>New Password</label><input type="password" id="newPw" autocomplete="new-password"></div>' +
      '<div class="form-group"><label>Confirm New Password</label><input type="password" id="confirmPw" autocomplete="new-password"></div>',
      '<button class="btn btn-primary" data-ops="profile-password" onclick="changePassword()">Update Password</button>') +
    '<br>' +
    downloadDataCard() +
    '<br>' +
    closeAccountCard();
}

// Paint the header chip's picture (or the initial letter) from STATE.user.avatar_url, and keep the
// Profile screen's preview in step.
function paintAvatar() {
  const u = STATE.user || {};
  const el = document.getElementById('userAvatar');
  if (el) {
    if (u.avatar_url) {
      el.style.backgroundImage = 'url(' + u.avatar_url + ')';
      el.style.backgroundSize = 'cover';
      el.style.backgroundPosition = 'center';
      el.textContent = '';
    } else {
      el.style.backgroundImage = '';
      el.textContent = ((u.name || u.email || '?')[0] || '?').toUpperCase();
    }
  }
  const img = document.getElementById('avatarImg');
  if (img) {
    if (u.avatar_url) { img.src = u.avatar_url; img.style.display = ''; }
    else { img.removeAttribute('src'); img.style.display = 'none'; }
  }
  // The Remove control exists only while a picture does: an account with initials is never offered
  // a button that would remove nothing (kanban t_d6991cd1).
  const rm = document.getElementById('avatarRemove');
  if (rm) rm.style.display = u.avatar_url ? '' : 'none';
}

async function saveProfile() {
  const nameEl = document.getElementById('profileName');
  const compEl = document.getElementById('profileCompany');
  const name = nameEl ? nameEl.value.trim() : '';
  if (!name) { toast('Name cannot be empty', 'error'); return; }
  const company = compEl ? compEl.value.trim() : '';
  const userEl = document.getElementById('profileUsername');
  const username = userEl ? userEl.value.trim() : '';
  try {
    await API.put('/profile', { name: name, username: username, company: company });
    STATE.user.name = name;
    STATE.user.company = company;
    STATE.user.username = username;
    localStorage.setItem('crm_user', JSON.stringify(STATE.user));
    paintAvatar();
    toast('Profile updated', 'success');
  } catch(e) {
    toast('Failed to update profile: ' + e.message, 'error');
  }
}

// Ask to move the sign-in address (kanban t_bd31809e). The console only REQUESTS the change: the app
// mails a confirmation link to the NEW address and the address becomes the sign-in identity when that
// link is opened, so a typo can never lock the account out.
async function requestEmailChange() {
  const el = document.getElementById('newSignInEmail');
  const next = el ? el.value.trim() : '';
  if (!next) { toast('Enter the new email address', 'error'); return; }
  try {
    const r = await API.post('/auth/email-change', { new_email: next });
    toast((r && r.message) || 'Check the new address for a confirmation link. Your sign-in email stays the same until you open it.', 'success');
    if (el) el.value = '';
  } catch (e) {
    toast('Could not start the change: ' + e.message, 'error');
  }
}

// The picture is multipart, so it cannot go through API.call (which pins Content-Type: json).
async function uploadAvatar(input) {
  const f = input && input.files && input.files[0];
  if (!f) return;
  // Same browser-side shrink as the tenant profile (2026-12-03): a photo over the server's ~2 MB
  // ceiling is scaled to fit instead of being refused with a status line.
  const MAX_PICTURE = 2 * 1024 * 1024;
  let toSend = f;
  if (f.size > MAX_PICTURE - 131072) {
    try { toSend = await csShrinkImage(f, MAX_PICTURE - 131072, 1600); } catch (_) { toSend = null; }
    if (!toSend || toSend.size > MAX_PICTURE - 131072) {
      toast('That picture could not be shrunk to fit — please choose a smaller one.', 'error');
      return;
    }
  }
  const fd = new FormData();
  const sendName = (toSend !== f)
    ? (String(f.name || 'picture').replace(/\.[^.]+$/, '') + '.jpg')
    : (f.name || 'picture');
  fd.append('file', toSend, sendName);
  try {
    const res = await fetch('/api/profile/avatar', {
      method: 'POST',
      headers: { 'Authorization': 'Bearer ' + STATE.token },
      body: fd
    });
    if (!res.ok) {
      // 2026-11-18: the fallback here was the transport's own "HTTP 500". A person cannot
      // act on a status line, so a failure the server did not explain now says what failed.
      let msg = 'The picture could not be uploaded. Please try again.';
      try { const e = await res.json(); if (e && typeof e.message === 'string') msg = e.message; } catch(_){}
      throw new Error(msg);
    }
    const d = await res.json();
    STATE.user.avatar_url = d.avatar_url || '';
    localStorage.setItem('crm_user', JSON.stringify(STATE.user));
    paintAvatar();
    toast('Picture updated', 'success');
  } catch(e) {
    toast('Upload failed: ' + e.message, 'error');
  }
}

// The REMOVAL twin of uploadAvatar (kanban t_d6991cd1). Until this existed the picture could only
// ever be REPLACED — the upload upserts the row — so an operator who wanted their initials back had
// no way to ask. DELETE /api/profile/avatar clears BOTH the stored bytes and `users.avatar_url`
// server-side, in one transaction, and answers `avatar_url: ""` so this can repaint from the
// response rather than re-reading the profile. The route writes the SESSION's own user: there is no
// id in the request, so nothing here can remove anyone else's picture.
async function removeAvatar() {
  if (!(STATE.user && STATE.user.avatar_url)) { toast('There is no picture to remove', 'error'); return; }
  if (!window.confirm('Remove your profile picture?')) return;
  try {
    const res = await fetch('/api/profile/avatar', {
      method: 'DELETE',
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (!res.ok) {
      // 2026-11-18: the fallback here was the transport's own "HTTP 500". A person cannot
      // act on a status line, so a failure the server did not explain now says what failed.
      let msg = 'The picture could not be removed. Please try again.';
      try { const e = await res.json(); if (e && typeof e.message === 'string') msg = e.message; } catch(_){}
      throw new Error(msg);
    }
    STATE.user.avatar_url = '';
    localStorage.setItem('crm_user', JSON.stringify(STATE.user));
    paintAvatar();
    toast('Picture removed', 'success');
  } catch(e) {
    toast('Remove failed: ' + e.message, 'error');
  }
}

// ── DOWNLOAD MY DATA (2026-11-19) ────────────────────────────────────────────────────────────
// GET /api/account/export has been mounted on the account router since it shipped: it answers the
// CALLER'S OWN workspace as one JSON file and names, in the file's own `excluded` field, the few
// things it deliberately leaves out. THIS console had no way to ask for it, so a customer who wanted
// their own copy had to open a support ticket — a backend route with no UI is a defect.
// Fetched directly, not through API.call: that helper parses JSON, and this response is a document
// meant to be handed to the browser's own download.
function downloadDataCard() {
  return card('Download my data',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Get your own copy of everything this ' +
      'workspace holds — your account and plan, the team, contacts and companies, pipelines and ' +
      'opportunities, lists and tags, mail and its folders, tickets, automations, scoring rules, ' +
      'tracked links and integration names — in one file you keep.</p>' +
    '<p class="form-hint">Nothing that could be used to sign in as anyone, or to act as this ' +
      'workspace, is included: no passwords or password hashes, no API-key secrets (each key\'s ' +
      'prefix and dates are here), no webhook signing secrets, no connected-app credentials, and no ' +
      'unopened invite links. The file itself lists exactly what was left out and why.</p>',
    '<button class="btn btn-secondary" data-ops="profile-download-data" id="downloadDataBtn" onclick="crmDownloadData()">Download my data</button>');
}

window.crmDownloadData = async function () {
  const btn = document.getElementById('downloadDataBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Preparing…'; }
  try {
    const res = await fetch('/api/account/export', {
      headers: Object.assign({ 'Accept': 'application/json' }, STATE.token ? { 'Authorization': 'Bearer ' + STATE.token } : {})
    });
    if (!res.ok) {
      let said = '';
      try { const d = await res.json(); said = (d && typeof d.message === 'string') ? d.message : ''; } catch(_) {}
      throw new Error(said || 'The file could not be prepared. Please try again.');
    }
    const blob = await res.blob();
    const stamp = new Date().toISOString().slice(0, 10);
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'coreswift-export-' + stamp + '.json';
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 4000);
    toast('Your file is downloading', 'success');
  } catch (e) {
    toast((e && e.message) || 'The file could not be prepared', 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Download my data'; }
  }
};

// ── CLOSE MY ACCOUNT (2026-11-19) ────────────────────────────────────────────────────────────
// POST /api/auth/close-account has been mounted since 2026-11-13 (it records closed_at, moves the
// session line one second into the future, retires every API key and closes every way back in) and
// THIS console had no way to press it. The customer SPA (www-app/coreswift) has carried the card
// all along, so a customer who signs in at the admin host had to open a support ticket to leave:
// a backend route with no UI is a defect. Hidden while impersonating, because the route acts on the
// CALLER — on this console that would close the CUSTOMER's account, not the operator's own. The
// server re-checks the password AND the word CLOSE, and refuses a platform-operator account with a
// sentence of its own; that sentence is printed here rather than flattened into a generic failure.
function closeAccountCard() {
  if (localStorage.getItem(IMP_ORIG_KEY)) return '';
  return card('Closing your account',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Closing stops new sign-ins and switches ' +
      'off every connected device and API key. Your workspace and its records stay with us, so nothing ' +
      'you collected is destroyed, and support can reopen the account if you change your mind. This ' +
      'cannot be undone from this screen — type <strong>CLOSE</strong> to confirm.</p>' +
    '<div class="form-group"><label>Current password</label>' +
      '<input type="password" id="closeAcctPw" autocomplete="current-password" aria-label="Current password to close the account"></div>' +
    '<div class="form-group"><label>Type CLOSE to confirm</label>' +
      '<input type="text" id="closeAcctWord" placeholder="CLOSE" autocomplete="off" aria-label="Type CLOSE to confirm"></div>' +
    '<p class="form-hint">A platform operator account cannot be closed from this screen; the server refuses it and says why.</p>',
    '<button class="btn btn-danger" data-ops="profile-close-account" id="closeAcctBtn" onclick="crmCloseAccount()">Close my account</button>');
}

window.crmCloseAccount = async function () {
  if (localStorage.getItem(IMP_ORIG_KEY)) { toast('Stop impersonating first', 'error'); return; }
  const pwEl = document.getElementById('closeAcctPw');
  const wordEl = document.getElementById('closeAcctWord');
  const btn = document.getElementById('closeAcctBtn');
  const pw = (pwEl && pwEl.value) || '';
  const word = ((wordEl && wordEl.value) || '').trim();
  if (!pw) { toast('Enter your current password', 'error'); return; }
  if (word.toUpperCase() !== 'CLOSE') { toast('Type CLOSE to confirm', 'error'); return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Closing…'; }
  try {
    // Posted DIRECTLY, not through API.call: a wrong password is the contract's 401 "Your password
    // is incorrect", and API.call's 401 arm signs the user out — which would read as "the account
    // closed" to the person watching. A real closure ends this session on purpose, so on success the
    // tab drops its own token and returns to the sign-in screen.
    const res = await fetch('/api/auth/close-account', {
      method: 'POST',
      headers: Object.assign({ 'Content-Type': 'application/json' }, STATE.token ? { 'Authorization': 'Bearer ' + STATE.token } : {}),
      body: JSON.stringify({ password: pw, confirm: word })
    });
    let d = {};
    try { d = await res.json(); } catch(_) {}
    if (!res.ok) {
      const said = d && (typeof d.message === 'string' ? d.message : (typeof d.error === 'string' ? d.error : ''));
      throw new Error(said || 'The account could not be closed. Please try again.');
    }
    toast('Your account is closed. You will be signed out now.', 'success');
    setTimeout(() => logout(true), 1200);
  } catch (e) {
    if (btn) { btn.disabled = false; btn.textContent = 'Close my account'; }
    toast((e && e.message) || 'The account could not be closed', 'error');
  }
};

async function changePassword() {
  const current = document.getElementById('currentPw').value;
  const newPw = document.getElementById('newPw').value;
  const confirm = document.getElementById('confirmPw').value;
  if (newPw !== confirm) { toast('Passwords do not match', 'error'); return; }
  if (newPw.length < 8) { toast('New password must be at least 8 characters', 'error'); return; }
  try {
    // Deliberately NOT through API.call: a wrong current password is the contract's 401
    // "Current password is incorrect", and API.call's generic 401 handler would sign the user OUT
    // (losing their typed input) instead of showing the sentence.
    const res = await fetch('/api/profile/password', {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + STATE.token },
      body: JSON.stringify({ current_password: current, new_password: newPw })
    });
    let d = {};
    try { d = await res.json(); } catch(_) {}
    if (!res.ok) throw new Error(d && typeof d.message === 'string' ? d.message : 'The password could not be changed. Please try again.');
    toast('Password updated', 'success');
    document.getElementById('currentPw').value = '';
    document.getElementById('newPw').value = '';
    document.getElementById('confirmPw').value = '';
  } catch(e) {
    toast('Failed: ' + e.message, 'error');
  }
}
TAB_RENDERERS['profile'] = () => {
    return pageHeader('Profile Settings', 'Your name, company, password and picture') +
    '<div id="profileWrap"><div class="loading-wrap"><div class="spinner"></div> Loading your profile...</div></div>';
  };

TAB_LOADERS['profile'] = async () => { await loadProfileTab(); };
