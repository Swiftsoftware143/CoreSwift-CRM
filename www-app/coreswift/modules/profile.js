/* CoreSwift console module: profile
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */


// ========== ASYNC TAB LOADERS (fetch real data) ==========
// Harness identities live in DELIBERATE TEST workspaces (`tenants.probe_harness IS NOT NULL`), and
// only the SERVER knows that truth. Until 2026-12-02 this screen hid them by GUESSING from the address
// shape, which both badged real people whose address looks probe-ish and could miss a probe with a
// plain address; worse, the server's own `?include_probe=1` door (added 2026-11-30) had no screen at
// all, so an operator could not reach the harness rows to audit them. The list now asks the server,
// and this switch is the control that sends it.
let CS_SHOW_TEST_USERS = false;
// PAGING (2026-12-02). The API has honoured page/per_page since 2026-11-25 and the console pinned one
// fixed page of 50 with no way past it, so on a workspace with more than 50 people the rest were
// unreachable and the caption ("137 people") sat above 50 rows. These three hold the rendered state.
let USERS_PAGE = 1;
let USERS_ACCUM = [];      // the rows rendered so far (pages 1..n)
let USERS_TOTAL = 0;       // the server's filtered total for the current query
  // Delete a person across tenants (platform admin only). One request, one answer: the API decides
  // whether the row goes or the action is refused, and the sentence the operator reads is the API's.
  window.csDeleteUser = async function (id, email) {
    if (!id) return;
    const who = email || 'this person';
    if (!confirmThen('Delete ' + who + ' permanently?\n\n'
      + 'This removes their login and their place in this account for good.\n'
      + 'Their deals, notes and invoice history stay, and are no longer assigned to anyone.')) return;
    try {
      const r = await API.del('/admin/users/' + id);
      if (r && r.deleted) toast('Deleted ' + who + '.', 'success');
      else if (r && r.deactivated) toast('Deactivated — ' + (r.reason || 'history is kept.'), 'success');
      else toast('The API did not report a deletion.', 'error');
      if (TAB_LOADERS['users']) TAB_LOADERS['users']();
    } catch (e) {
      // 400/403/404 carry the reason (self, owner, last admin, unknown id). Show it as written.
      toast(e.message || 'Could not delete.', 'error');
    }
  };

// ── PROFILE screen (kanban t_87b857f8) ───────────────────────────────────────────────────────────
// GET /api/profile carries the caller's OWN record: name, company, the picture URL and the REAL
// plan_name. The screen is filled by a loader because a renderer runs before its HTML exists.
async function loadProfileTab() {
  const el = document.getElementById('profileWrap');
  if (!el) return;
  let p;
  try { p = await API.get('/profile'); }
  catch (e) { famErr(el, 'Profile', e); return; }
  // Keep the header chip and the local cache in step with the record we just read.
  STATE.user = Object.assign({}, STATE.user, {
    name: p.name, email: p.email, role: p.role, avatar_url: p.avatar_url || ''
  });
  localStorage.setItem('crm_user', JSON.stringify(STATE.user));
  paintAvatar();
  const plan = p.plan_name || STATE.planName || '';
  el.innerHTML =
    card('Profile picture',
      '<div style="display:flex;align-items:center;gap:16px;flex-wrap:wrap">' +
        '<img id="avatarImg" alt="Your profile picture" style="width:72px;height:72px;border-radius:50%;object-fit:cover;background:var(--bg-secondary);display:' + (p.avatar_url ? '' : 'none') + '"' + (p.avatar_url ? ' src="' + escapeHtml(p.avatar_url) + '"' : '') + '>' +
        '<div><input type="file" id="avatarInput" aria-label="Profile picture to upload" accept="image/png,image/jpeg,image/gif,image/webp" onchange="uploadAvatar(this)">' +
        // The REMOVAL twin of the upload (kanban t_d6991cd1). Until this existed the picture could
        // only ever be REPLACED (the upload upserts), so a customer who wanted their initials back
        // had no way to ask. Painted only while a picture exists; paintAvatar() keeps it in step
        // after an upload and after a removal.
        '<button type="button" class="btn btn-secondary" id="avatarRemove" data-ops="profile-avatar-remove" onclick="removeAvatar()" style="margin-left:8px;' + (p.avatar_url ? '' : 'display:none;') + '">Remove picture</button>' +
        '<p class="form-hint" style="margin-top:6px">PNG, JPEG, GIF or WebP. A bigger picture is shrunk for you. Shown in the header and on this page.</p></div>' +
      '</div>', '') +
    '<br>' +
    card('Profile Information',
      '<div class="form-group"><label for="profileName">Name</label><input type="text" id="profileName" maxlength="100" value="' + escapeHtml(p.name || '') + '"></div>' +
      '<div class="form-group"><label for="profileCompany">Company</label><input type="text" id="profileCompany" maxlength="255" value="' + escapeHtml(p.company || '') + '"> <span class="form-hint">Optional — clear it to remove the company.</span></div>' +
      '<div class="form-group"><label for="profileUsername">Username</label><input type="text" id="profileUsername" maxlength="100" value="' + escapeHtml(p.username || '') + '"> <span class="form-hint">Optional &mdash; a short name the console can show next to your activity. Clear it to remove it.</span></div>' +
      '<div class="form-group"><label for="profileEmail">Email</label><input type="email" id="profileEmail" value="' + escapeHtml(p.email) + '" disabled style="opacity:.6"> <span class="form-hint">This is the address you sign in with &mdash; change it in <strong>Sign-in email</strong> directly below.</span></div>' +
      '<div class="form-group"><label for="profileLevel">Level</label><input type="text" id="profileLevel" value="' + escapeHtml(plan || '—') + '" disabled style="opacity:.6"> <span class="form-hint">Your plan</span></div>',
      '<button class="btn btn-primary" data-ops="profile-save" onclick="saveProfile()">Save Changes</button>') +
    '<br>' +
    // NOTIFICATIONS ON YOUR PHONE (kanban t_f85cab54, David 2026-12-16): ONE record, TWO surfaces.
    // The phone app's Notifications settings screen and this card read and save the SAME endpoints
    // (GET|PUT /api/notifications/preferences), so a switch changed here is what the phone shows and
    // the other way round. Labels come from the server's own plain-words list (never a raw type key),
    // so the two surfaces cannot drift in wording either.
    card('Notifications',
      '<div id="profileNotifications"><div class="loading-wrap"><div class="spinner"></div> Loading notification settings...</div></div>',
      '<button type="button" class="btn btn-primary" data-ops="notif-prefs-save" onclick="saveNotifPrefs()">Save notification settings</button>') +
    '<br>' +
    // The sign-in address, changeable by the customer (kanban t_bd31809e). CoreSwift was the only app
    // of the six that made this a support ticket. This card only ASKS: the app mails a confirmation
    // link to the NEW address, and the address becomes the sign-in identity when that link is opened —
    // which is what stops a typo, or someone else at an unlocked screen, locking the account out.
    card('Sign-in email',
      '<p style="color:var(--text-secondary);margin:0 0 10px">You sign in with <strong>' + escapeHtml(p.email) + '</strong>. To move it to another address we email a confirmation link to the <strong>new</strong> address. Nothing changes until you open that link &mdash; your current address keeps working, and so does your password.</p>' +
      '<div class="form-group"><label for="newSignInEmail">New email address</label><input type="email" id="newSignInEmail" autocomplete="email" placeholder="you@yourcompany.com"> <span class="form-hint">The link works once and expires in 2 hours.</span></div>',
      '<button class="btn btn-primary" data-ops="profile-email-change" onclick="requestEmailChange()">Send confirmation link</button>') +
    '<br>' +
    card('Change Password',
      '<div class="form-group"><label for="newPw">New Password</label><input type="password" id="newPw" autocomplete="new-password"></div>' +
      '<div class="form-group"><label for="confirmPw">Confirm New Password</label><input type="password" id="confirmPw" autocomplete="new-password"></div>' +
      '<div class="form-group"><label for="currentPw">Current Password</label><input type="password" id="currentPw" autocomplete="current-password"> <span class="form-hint">Required — proves it is really you.</span></div>',
      '<button class="btn btn-primary" data-ops="profile-password" onclick="changePassword()">Update Password</button>') +
    '<br>' +
    // SIGN OUT OF ALL DEVICES (2026-12-09). Until this existed, the only session control was the
    // ordinary sign-out, which ends ONE browser — so a laptop left behind, a phone that changed
    // hands or a shared machine stayed signed in until its token expired. The server
    // moves the account's own session line (`users.sessions_valid_from`), which is the column every
    // credential is already judged against, so every device is retired at once — including this one.
    card('Where you are signed in',
      '<p style="color:var(--text-secondary);margin:0 0 10px">Each device you sign in on keeps its own session. If you have signed in somewhere you no longer use &mdash; an old laptop, a borrowed computer, a phone you have replaced &mdash; this ends <strong>every</strong> session on your account at once, including this one. Your data, your password and your plan are untouched, and signing in again works normally.</p>' +
      '<p class="form-hint" style="margin:0">People on your team are not affected: this signs out your own sessions only.</p>',
      '<button class="btn btn-secondary" data-ops="profile-logout-all" onclick="signOutEverywhere()">Sign out of all devices</button>') +
    '<br>' +
    // CONTACTS IN YOUR OWN ADDRESS BOOK (kanban t_c335f8fa). Apple Contacts, Thunderbird and Outlook
    // can subscribe to this workspace's contacts over CardDAV. A DAV client cannot send a session
    // token, so it signs in with the person's email and an APP PASSWORD minted here — the console
    // password itself is never pasted into a mail client, and revoking a password cuts that device
    // off without touching anything else.
    card('Contacts and calendar in your own apps (Apple, Thunderbird, Outlook)',
      '<p style="color:var(--text-secondary);margin:0 0 12px">Add this workspace&rsquo;s contacts <em>and</em> its calendar to <strong>Apple Contacts</strong>, <strong>Apple Calendar</strong>, <strong>Thunderbird</strong> or <strong>Outlook</strong> and keep them in step both ways: a card or an event you add on your phone appears in the console, and one you create here appears on the device. No invitations are sent from the calendar.</p>' +
      '<div class="form-group"><label>Contacts server address</label>' +
        '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap"><code id="davServerUrl">https://app.coreswiftcrm.com/dav/</code>' +
        '<button type="button" class="btn btn-secondary" onclick="tlCopyUrl(document.getElementById(\'davServerUrl\').textContent, this)">Copy</button></div>' +
        '<span class="form-hint">Paste this where the client asks for a CardDAV or address book server.</span></div>' +
      '<div class="form-group"><label>Calendar address</label>' +
        '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap"><code id="davCalendarUrl">https://app.coreswiftcrm.com/dav/calendars/</code>' +
        '<button type="button" class="btn btn-secondary" onclick="tlCopyUrl(document.getElementById(\'davCalendarUrl\').textContent, this)">Copy</button></div>' +
        '<span class="form-hint">Paste this where the client asks for a CalDAV or calendar server. It holds one calendar, named CoreSwift, with single events only.</span></div>' +
      '<div class="form-group"><label>User name</label><code id="davUserName">' + escapeHtml(p.email) + '</code>' +
        '<span class="form-hint">Your sign-in email. The password is an app password below &mdash; never your console password.</span></div>' +
      '<div id="appPwNew" role="status" style="display:none;margin:0 0 14px;padding:12px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary)"></div>' +
      '<div class="form-group"><label for="appPwLabel">Name this password</label>' +
        '<input type="text" id="appPwLabel" maxlength="100" placeholder="iPhone Contacts">' +
        '<span class="form-hint">So you can tell the devices apart when you revoke one.</span></div>' +
      '<div id="appPwArea"><div class="loading-wrap"><div class="spinner"></div></div></div>',
      '<button class="btn btn-primary" data-ops="app-password-create" onclick="createAppPassword()">Create app password</button>') +
    '<br>' +
    // Where a customer turns when the console cannot do the thing they need (cron 2026-11-06).
    // The tenant shell carried NO support address anywhere: the guide told a reader "contact
    // support to change" the login email, and then named no address, so the instruction had no
    // way to be followed from inside the product. Every sibling console offers this same
    // mailto to the fleet's support address; this one was the exception.
    card('Need a hand?',
      '<p style="color:var(--text-secondary);margin:0 0 10px">Stuck on something, or need a change made to your account that this console does not offer yet? Our team reads every message sent here.</p>' +
      '<a class="btn btn-secondary" href="/contact.html">✉️ Contact us</a>' +
      '<span class="form-hint" style="margin-left:10px">/contact.html</span>', '') +
    '<br>' +
    // DOWNLOAD MY DATA (kanban t_e2ec5452) — the customer's OWN copy of the workspace. Until now
    // the only export was two CSV tables (contacts, opportunities), so an account leaving could
    // not take its pipelines, tickets, bookings, automations or mail with it. The document is built
    // FRESH on each press by GET /api/v1/account/export from the session's account — there is no id
    // to spoof — and this card is the fleet-standard door to it.
    card('Download my data',
      '<p style="color:var(--text-secondary);margin:0 0 10px">One file with everything this account holds: your contacts, companies, deals, pipelines, tags and lists, tickets and help-desk settings, calendars and bookings, automations and webhooks, messages, mail, plan and team. It is built fresh each time you press the button, and nothing that could be used to sign in as somebody &mdash; passwords, API-key secrets, webhook signing secrets &mdash; is ever in it.</p>' +
      '<button type="button" class="btn btn-secondary" id="dlDataBtn" data-ops="profile-download" onclick="downloadMyData()">Download my data</button>' +
      '<p id="dlDataMsg" role="status" style="margin:10px 0 0;font-size:13px;display:none"></p>', '') +
    '<br>' +
    // WHAT YOUR PLAN HAS USED (2026-12-11). The Android companion's Profile tab has shown the
    // workspace's live counters since 1.0.3, and the console showed the plan's NAME and nothing
    // about its ceilings — so the browser user had no way to see how close the workspace was to
    // the contact allowance the gates enforce. Both surfaces now read ONE answer,
    // GET /api/auth/me/usage, so the phone and the browser can never count differently.
    card('Your plan and what it has used',
      '<p style="color:var(--text-secondary);margin:0 0 12px">Live counts from this workspace, beside the ceilings your ' + escapeHtml(plan || 'current') + ' plan sets. Nothing here is estimated.</p>' +
      '<div id="planUsageBody"><div class="loading-wrap"><div class="spinner"></div></div></div>', '') +
    '<br>' +
    // DANGER ZONE (fleet standard §7, kanban t_48b65042) — the account's own exit doors, below a
    // full-width divider and LAST on the page. TWO separate actions with two consequence sentences:
    // `Cancel plan` closes (access ends, data kept 30 days, support can restore) and `Delete account
    // and data` erases (irreversible; only the billing documents tax law requires are kept). The
    // danger is stated in WORDS and carried by an icon, never by colour alone; both arms open a
    // confirmation dialog that re-checks the password and the typed word — and the SERVER re-checks
    // both, so a bare API call cannot skip either.
    '<div style="margin-top:28px;border-top:1px solid var(--border);padding-top:20px">' +
      '<div style="border:1.5px solid #dc2626;border-radius:10px;padding:18px;background:rgba(220,38,38,.06)">' +
        '<h3 style="color:#dc2626;margin:0 0 8px;font-size:16px;display:flex;align-items:center;gap:8px"><span aria-hidden="true">&#9888;</span> Danger zone</h3>' +
        '<p style="color:var(--text-secondary);margin:0 0 14px">These actions affect this whole account and everyone who signs in to it. Read each one before you press it.</p>' +
        '<div style="display:flex;flex-wrap:wrap;gap:10px;align-items:center">' +
          '<button type="button" class="btn btn-secondary" data-ops="danger-cancel-plan" onclick="dangerDialog(\'close\')">Cancel plan</button>' +
          '<button type="button" class="btn btn-primary" data-ops="danger-erase" onclick="dangerDialog(\'erase\')" style="background:#dc2626;border-color:#dc2626">Delete account and data</button>' +
        '</div>' +
        '<p style="color:var(--text-secondary);margin:12px 0 0;font-size:13px"><strong>Cancel plan</strong> ends your sign-in, every API key and billing, and keeps your data for 30 days. <strong>Delete account and data</strong> destroys the data and cannot be undone.</p>' +
      '</div>' +
    '</div>';
  // The app-password list needs its own fetch, so it cannot be part of the HTML string above.
  loadAppPasswords();
  // The usage card is a second read for the same reason: a failed read must paint a sentence,
  // never leave the page waiting on it.
  loadPlanUsage();
  // Notification settings live in their own card and come from GET /notifications/preferences —
  // the same endpoint the phone app's Notifications screen calls.
  loadNotifPrefs();
}

// ── Profile → Notifications (kanban t_f85cab54) ─────────────────────────────────────────────────
// The web half of push notifications. The switches and quiet hours are NOT stored here and not
// stored on the phone: both surfaces read and save the caller's own row through
// GET|PUT /api/notifications/preferences (session-scoped — the server takes the person from the
// session and accepts no user id). The server's `types` array carries the plain-words label for
// each switch, so the console never invents wording the phone does not use.
let NOTIF_PREFS_SAVING = false;

function notifBrowserTimezone() {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'; } catch (_) { return 'UTC'; }
}

async function loadNotifPrefs() {
  const area = document.getElementById('profileNotifications');
  if (!area) return;
  try {
    const d = await API.get('/notifications/preferences');
    paintNotifPrefs(d || {});
  } catch (e) {
    area.innerHTML = '<p style="color:var(--text-secondary);margin:0">' +
      escapeHtml(readFailed('your notification settings')) + '</p>';
  }
}

function paintNotifPrefs(prefs) {
  const area = document.getElementById('profileNotifications');
  if (!area) return;
  const types = Array.isArray(prefs.types) ? prefs.types : [];
  const qh = prefs.quiet_hours || {};
  const browserTz = notifBrowserTimezone();
  const savedTz = String(qh.timezone || '').trim();
  // A person who never saved anything gets the server default 'UTC'; on screen the person's own
  // browser zone is the sensible starting point (still editable, still saved on the same record).
  const tz = (savedTz && savedTz !== 'UTC') ? savedTz : (browserTz || savedTz || 'UTC');
  const start = qh.start || '22:00';
  const end = qh.end || '07:00';
  let h = '<p style="color:var(--text-secondary);margin:0 0 12px">Choose what reaches your phone. These are the <strong>same settings</strong> the CoreSwift phone app shows on its Notifications screen &mdash; change one here and the phone follows, and the other way round.</p>';
  h += '<div style="border-top:1px solid var(--border);padding-top:12px">' +
    '<div style="font-size:.78rem;letter-spacing:.04em;text-transform:uppercase;color:var(--text-muted);margin-bottom:6px">Notification types</div>';
  types.forEach(function (t) {
    const id = 'npType_' + String(t.key || '').replace(/[^a-z0-9_]/gi, '');
    const label = escapeHtml(t.label || '');
    h += '<div style="display:flex;align-items:center;justify-content:space-between;gap:12px;padding:8px 0;border-bottom:1px solid var(--border)">' +
      '<label for="' + id + '" style="font-size:.9rem;cursor:pointer;flex:1">' + label + '</label>' +
      '<input type="checkbox" id="' + id + '" data-np-key="' + escapeHtmlAttr(t.key || '') + '"' + (t.enabled !== false ? ' checked' : '') + ' style="width:18px;height:18px;cursor:pointer">' +
      '</div>';
  });
  h += '</div>' +
    '<div style="margin-top:16px">' +
      '<div style="font-size:.78rem;letter-spacing:.04em;text-transform:uppercase;color:var(--text-muted);margin-bottom:8px">Quiet hours</div>' +
      '<div style="display:flex;align-items:center;gap:10px;margin-bottom:6px">' +
        '<input type="checkbox" id="npQuietEnabled"' + (qh.enabled ? ' checked' : '') + ' style="width:18px;height:18px;cursor:pointer">' +
        '<label for="npQuietEnabled" style="font-size:.9rem;cursor:pointer">Pause phone notifications during quiet hours</label>' +
      '</div>' +
      '<p style="color:var(--text-secondary);margin:0 0 10px;font-size:.85rem">Nothing is pushed between these times; it is queued for the morning.</p>' +
      '<div style="display:flex;flex-wrap:wrap;gap:12px;align-items:flex-end">' +
        '<div><label for="npQuietStart" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:5px">Start</label>' +
          '<input type="time" id="npQuietStart" value="' + escapeHtmlAttr(start) + '" style="padding:8px 10px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)"></div>' +
        '<div><label for="npQuietEnd" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:5px">End</label>' +
          '<input type="time" id="npQuietEnd" value="' + escapeHtmlAttr(end) + '" style="padding:8px 10px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)"></div>' +
        '<div style="flex:1 1 200px"><label for="npQuietTz" style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:5px">Your time zone</label>' +
          '<input type="text" id="npQuietTz" value="' + escapeHtmlAttr(tz) + '" placeholder="America/New_York" style="width:100%;padding:8px 10px;border:1px solid var(--border);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary)"></div>' +
      '</div>' +
      '<p class="form-hint" style="margin:8px 0 0">Read in your own time zone, for example America/New_York. A window that crosses midnight (22:00 to 07:00) works as you would expect.</p>' +
    '</div>';
  area.innerHTML = h;
}

async function saveNotifPrefs() {
  if (NOTIF_PREFS_SAVING) return;
  const area = document.getElementById('profileNotifications');
  if (!area) return;
  const types = {};
  area.querySelectorAll('input[data-np-key]').forEach(function (el) {
    types[el.getAttribute('data-np-key')] = !!el.checked;
  });
  const enabledEl = document.getElementById('npQuietEnabled');
  const startEl = document.getElementById('npQuietStart');
  const endEl = document.getElementById('npQuietEnd');
  const tzEl = document.getElementById('npQuietTz');
  const qhOn = !!(enabledEl && enabledEl.checked);
  const start = startEl ? startEl.value.trim() : '';
  const end = endEl ? endEl.value.trim() : '';
  let tz = tzEl ? tzEl.value.trim() : '';
  if (!tz) tz = notifBrowserTimezone();
  if (qhOn && (!start || !end)) {
    toast('Choose a start and an end time for quiet hours, or switch quiet hours off.', 'error');
    return;
  }
  const payload = { types: types, quiet_hours: { enabled: qhOn, timezone: tz } };
  if (start) payload.quiet_hours.start = start;
  if (end) payload.quiet_hours.end = end;
  NOTIF_PREFS_SAVING = true;
  try {
    const saved = await API.put('/notifications/preferences', payload);
    paintNotifPrefs(saved || {});
    toast('Notification settings saved. Your phone app shows the same settings.', 'success');
  } catch (e) {
    toast((e && e.message) || 'Could not save your notification settings. Nothing was changed.', 'error');
  } finally {
    NOTIF_PREFS_SAVING = false;
  }
}

// ── Profile → App passwords (kanban t_c335f8fa) ─────────────────────────────────────────────
// The credentials a CardDAV client presents. The plaintext password is returned ONCE, by the
// create call, and never again: this screen can show when a password was last used and revoke it,
// but it cannot reveal it. The server address is read from the API (not hardcoded here) so the
// panel and the app cannot drift.
let APP_PW_ROWS = [];

async function loadAppPasswords() {
  const area = document.getElementById('appPwArea');
  if (!area) return;
  let d;
  try { d = await API.get('/dav/app-passwords'); }
  catch (e) {
    area.innerHTML = '<p role="status" style="color:var(--text-secondary);margin:0">Could not read your app passwords just now. Reload the page to try again.</p>';
    return;
  }
  const urlEl = document.getElementById('davServerUrl');
  if (urlEl && d.server_url) urlEl.textContent = d.server_url;
  const calEl = document.getElementById('davCalendarUrl');
  if (calEl && d.calendar_url) calEl.textContent = d.calendar_url;
  const userEl = document.getElementById('davUserName');
  if (userEl && d.username) userEl.textContent = d.username;
  APP_PW_ROWS = d.passwords || [];
  if (!APP_PW_ROWS.length) {
    area.innerHTML = '<p style="color:var(--text-secondary);margin:0">No app passwords yet. Name one above, press <strong>Create app password</strong>, then paste it into your contacts app.</p>';
    return;
  }
  let h = '<table style="width:100%;border-collapse:collapse"><thead><tr>' +
    '<th style="text-align:left;padding:8px;border-bottom:1px solid var(--border)">Name</th>' +
    '<th style="text-align:left;padding:8px;border-bottom:1px solid var(--border)">Created</th>' +
    '<th style="text-align:left;padding:8px;border-bottom:1px solid var(--border)">Last used</th>' +
    '<th style="text-align:left;padding:8px;border-bottom:1px solid var(--border)"></th>' +
    '</tr></thead><tbody>';
  APP_PW_ROWS.forEach(function (r) {
    const created = r.created_at ? new Date(r.created_at).toLocaleDateString() : '\u2014';
    const used = r.last_used_at ? new Date(r.last_used_at).toLocaleString() : 'Never';
    const revoked = !!r.revoked_at;
    h += '<tr' + (revoked ? ' style="opacity:.55"' : '') + '>' +
      '<td style="padding:8px;border-bottom:1px solid var(--border)">' + escapeHtml(r.label) +
        (revoked ? ' <span style="font-size:12px;color:var(--text-secondary)">(revoked)</span>' : '') + '</td>' +
      '<td style="padding:8px;border-bottom:1px solid var(--border)">' + escapeHtml(created) + '</td>' +
      '<td style="padding:8px;border-bottom:1px solid var(--border)">' + escapeHtml(used) + '</td>' +
      '<td style="padding:8px;border-bottom:1px solid var(--border);text-align:right">' +
        (revoked ? '' : '<button type="button" class="btn btn-secondary" data-ops="app-password-revoke" onclick="revokeAppPassword(\'' + r.id + '\')">Revoke</button>') +
      '</td></tr>';
  });
  h += '</tbody></table>';
  area.innerHTML = h;
}

async function createAppPassword() {
  const input = document.getElementById('appPwLabel');
  const label = ((input && input.value) || '').trim();
  if (!label) { toast('Name this password first \u2014 for example "iPhone Contacts".', 'error'); return; }
  const btn = document.querySelector('[data-ops="app-password-create"]');
  if (btn) btn.disabled = true;
  try {
    const res = await API.post('/dav/app-passwords', { label: label });
    const box = document.getElementById('appPwNew');
    if (box) {
      box.style.display = 'block';
      box.innerHTML = '<p style="margin:0 0 8px"><strong>Your new app password</strong> \u2014 copy it now; it is shown only once.</p>' +
        '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">' +
          '<code id="appPwValue" style="font-size:15px;padding:8px 10px;background:var(--bg-secondary);border-radius:6px">' + escapeHtml(res.password) + '</code>' +
          '<button type="button" class="btn btn-secondary" onclick="tlCopyUrl(document.getElementById(\'appPwValue\').textContent, this)">Copy</button>' +
        '</div>' +
        '<p class="form-hint" style="margin:8px 0 0">In your contacts app use server <code>' + escapeHtml(res.server_url) + '</code>, user <strong>' + escapeHtml(res.username) + '</strong>, and this password.</p>';
    }
    if (input) input.value = '';
    toast('App password created', 'success');
    loadAppPasswords();
  } catch (e) {
    toast('Could not create the app password: ' + e.message, 'error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function revokeAppPassword(id) {
  const row = (APP_PW_ROWS || []).filter(function (r) { return r.id === id; })[0];
  const label = row ? row.label : 'this password';
  if (!confirmThen('Revoke "' + label + '"? Any device using it stops syncing straight away.')) return;
  try {
    await API.del('/dav/app-passwords/' + encodeURIComponent(id));
    toast('App password revoked', 'success');
    loadAppPasswords();
  } catch (e) {
    toast('Could not revoke it: ' + e.message, 'error');
  }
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
  const userEl  = document.getElementById('profileUsername');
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

// Ask to move the sign-in address (kanban t_bd31809e). This only REQUESTS the change: the app mails
// a confirmation link to the NEW address and `users.email` does not move until that link is opened.
// The console therefore says what will happen rather than what happened — the customer who typed a
// wrong address finds out from an inbox that never receives anything, and their sign-in is untouched.
async function requestEmailChange() {
  const el = document.getElementById('newSignInEmail');
  const next = el ? el.value.trim() : '';
  if (!next) { toast('Enter the new email address', 'error'); return; }
  try {
    const r = await API.post('/auth/email-change', { new_email: next });
    toast((r && r.message) || 'Check the new address for a confirmation link. Your sign-in email stays the same until you open it.', 'success');
    if (el) el.value = '';
  } catch(e) {
    toast('Could not start the change: ' + e.message, 'error');
  }
}

// The picture is multipart, so it cannot go through API.call (which pins Content-Type: json).
async function uploadAvatar(input) {
  const f = input && input.files && input.files[0];
  if (!f) return;
  // The panel used to say "up to 2 MB" and refuse anything larger in the customer's own words
  // (measured live 2026-10-25: a 3 MB photo answered the raw "Upload failed: HTTP 413"). That
  // still left a phone photo unusable, so the check below SHRINKS instead of refusing.
  const MAX_PICTURE = 2 * 1024 * 1024;
  const PICTURE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
  if (f.type && PICTURE_TYPES.indexOf(String(f.type).toLowerCase()) < 0) {
    toast('That file is ' + String(f.type) + ' — please choose a PNG, JPEG, GIF or WebP picture.', 'error');
    try { input.value = ''; } catch (_) { }
    return;
  }
  // A phone photo is 3-8 MB, so "choose a smaller one" left the customer stuck with no way to
  // comply (measured live 2026-10-25: a 3 MB photo answered "Upload failed: HTTP 413"; the client
  // guard that followed then refused the same file outright). Shrink it HERE instead, and the
  // customer's own photo just works (kanban 2026-12-03).
  let toSend = f;
  if (f.size > MAX_PICTURE - 131072) {
    try { toSend = await csShrinkImage(f, MAX_PICTURE - 131072, 1600); } catch (_) { toSend = null; }
    if (!toSend || toSend.size > MAX_PICTURE - 131072) {
      toast('That picture could not be shrunk to fit — please choose a smaller one.', 'error');
      try { input.value = ''; } catch (_) { }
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
      // A 413 here means the picture passed the browser guard and the SERVER refused the size
      // (a proxy limit lower than 2 MB). Say that in words rather than echoing the status code.
      if (res.status === 413) {
        try { input.value = ''; } catch (_) { }
        throw new Error('that picture is too large for the server to accept — please choose a smaller one');
      }
      let msg = 'HTTP ' + res.status;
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
// ever be REPLACED — the upload upserts the row — so a customer who wanted their initials back had
// no way to ask. DELETE /api/profile/avatar clears BOTH the stored bytes and `users.avatar_url`
// server-side, in one transaction, and answers `avatar_url: ""` so this can repaint from the
// response rather than re-reading the profile. The route writes the SESSION's own user: there is no
// id in the request, so nothing here can remove anyone else's picture.
async function removeAvatar() {
  if (!(STATE.user && STATE.user.avatar_url)) { toast('There is no picture to remove', 'error'); return; }
  if (!confirmThen('Remove your profile picture? Your initials show in place of it until you upload another.')) return;
  try {
    const res = await fetch('/api/profile/avatar', {
      method: 'DELETE',
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (!res.ok) {
      let msg = 'HTTP ' + res.status;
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

async function changePassword() {
  const current = document.getElementById('currentPw').value;
  const newPw = document.getElementById('newPw').value;
  const confirm = document.getElementById('confirmPw').value;
  if (newPw !== confirm) { toast('Passwords do not match', 'error'); return; }
  if (newPw.length < 8) { toast('New password must be at least 8 characters', 'error'); return; }
  try {
    // Deliberately NOT through API.call: a wrong current password is the contract's 401
    // "Current password is incorrect", and API.call's generic 401 handler would sign the user OUT
    // (and lose their typed input) instead of showing the sentence. Only an expired session's 401
    // means "log out", and that is not what this route reports.
    const res = await fetch('/api/profile/password', {
      method: 'PUT',
      headers: {
        'Content-Type': 'application/json',
        'Authorization': 'Bearer ' + STATE.token
      },
      body: JSON.stringify({ current_password: current, new_password: newPw })
    });
    let d = {};
    try { d = await res.json(); } catch(_) {}
    if (!res.ok) {
      throw new Error(d && typeof d.message === 'string' ? d.message : ('HTTP ' + res.status));
    }
    toast('Password updated', 'success');
    document.getElementById('currentPw').value = '';
    document.getElementById('newPw').value = '';
    document.getElementById('confirmPw').value = '';
  } catch(e) {
    // The API's own sentence (e.g. "Current password is incorrect") is what the user acts on.
    toast(e.message, 'error');
  }
}

// SIGN OUT OF ALL DEVICES (2026-12-09). One button, one server call, and then the ordinary local
// sign-out runs EVEN IF the call failed — a dead network must never leave a person stuck inside a
// session they asked to end. The confirm names the one thing that surprises people: this browser is
// signed out too.
function signOutEverywhere() {
  confirmThen(
    'Sign out of all devices?\n\n' +
    'Every session on your account ends at once, including this one, and every device — phone, ' +
    'laptop, tablet — has to sign in again with your password. Your data and your plan are not ' +
    'changed.',
    async function () {
      const btn = document.querySelector('[data-ops="profile-logout-all"]');
      if (btn) { btn.disabled = true; btn.textContent = 'Signing out…'; }
      try {
        const res = await fetch('/api/auth/logout-all', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + STATE.token }
        });
        // A 401 is the good case here only if the line had ALREADY moved (a double press); either way
        // the local sign-out below is what the person asked for, so it runs whatever the answer.
        if (!res.ok && res.status !== 401) {
          let d = {};
          try { d = await res.json(); } catch (_) {}
          toast((d && (d.message || d.error)) || ('Could not sign out everywhere (HTTP ' + res.status + ')'), 'error');
        }
      } catch (e) {
        toast('Could not reach the server — this device will still be signed out.', 'error');
      }
      logout();
    }
  );
}

// ── DOWNLOAD MY DATA (kanban t_e2ec5452) ───────────────────────────────────────────────────────
// The route answers a DOCUMENT (a JSON file the browser must
// SAVE), not a value this page renders, so it is fetched directly instead of through API.call,
// which always parses the body as JSON. The filename comes from the server's Content-Disposition
// when it sends one, and every refusal is printed in the card rather than swallowed.
function downloadMyData() {
  const btn = document.getElementById('dlDataBtn');
  const msg = document.getElementById('dlDataMsg');
  const say = (text, ok) => {
    if (!msg) return;
    msg.textContent = text;
    msg.style.color = ok ? '#047857' : '#b91c1c';
    msg.style.display = 'block';
  };
  const refusal = (body, status) => {
    try {
      const d = JSON.parse(body);
      if (d && typeof d.error === 'string' && d.error) return d.error;
      if (d && typeof d.message === 'string' && d.message) return d.message;
    } catch (e) { /* not JSON — fall through to the status */ }
    return 'Could not build your copy (error ' + status + ').';
  };
  if (msg) msg.style.display = 'none';
  if (btn) { btn.disabled = true; btn.textContent = 'Building your file…'; }
  fetch('/api/v1/account/export', {
    headers: STATE.token ? { 'Authorization': 'Bearer ' + STATE.token } : {},
    cache: 'no-store'
  })
    .then(r => {
      if (!r.ok) return r.text().then(t => { throw new Error(refusal(t, r.status)); });
      let name = 'coreswift-account-' + new Date().toISOString().slice(0, 10) + '.json';
      const m = /filename="?([^";]+)"?/i.exec(r.headers.get('content-disposition') || '');
      if (m && m[1]) name = m[1];
      return r.blob().then(bl => {
        const a = document.createElement('a');
        a.href = URL.createObjectURL(bl);
        a.download = name;
        document.body.appendChild(a);
        a.click();
        setTimeout(() => { try { URL.revokeObjectURL(a.href); } catch (e) { /* revoked */ } a.remove(); }, 1500);
        say('Your copy has been downloaded.', true);
      });
    })
    .catch(e => say((e && e.message) || 'Could not build your copy', false))
    .then(() => { if (btn) { btn.disabled = false; btn.textContent = 'Download my data'; } });
}

// ── DANGER ZONE: cancel plan (close) and delete account and data (erase) ─────────────────────────
// Fleet standard §3-§7 (docs/account-closure-erasure-standard-2026-11-24.md). TWO operations, never
// one button: `close` ends access and keeps the data (reversible for 30 days), `erase` destroys the
// workspace (irreversible, only the billing documents tax law requires are kept). One dialog shape
// serves both; the SERVER owns every rule — the typed word, the password, the platform-admin
// refusal, the portfolio refusal — so each refusal sentence is printed here exactly as received.
// Posted directly, not through API.call, for the same reason changePassword is: API.call's 401 arm
// calls logout(), so a wrong password would look like an expired session instead of the sentence the
// customer needs to read.
const DANGER_ACTIONS = {
  close: {
    title: 'Cancel plan?',
    word: 'CLOSE',
    endpoint: '/api/auth/close-account',
    intro: 'This ends your sign-in, every API key on the account and billing. <strong>Your data is kept for 30 days</strong> &mdash; contact support inside that window and they can restore the account.',
    deleted: ['Nothing. Closing keeps every contact, deal, booking and message.'],
    kept: 'nothing is deleted &mdash; support can restore the account within 30 days.',
    confirmLabel: 'Cancel plan',
    busyLabel: 'Cancelling',
    done: 'Your account is closed. You can restore it within 30 days by contacting support.'
  },
  erase: {
    title: 'Delete account and data?',
    word: 'DELETE',
    endpoint: '/api/auth/erase-data',
    intro: 'This permanently deletes this workspace and everything in it. <strong>It cannot be undone</strong> and there is no restore.',
    deleted: [
      'contacts, companies, deals, pipelines, tags and lists',
      'tickets, help-desk articles and conversations',
      'calendars, bookings and booking forms',
      'automations, webhooks and connected apps',
      'email campaigns, templates, mailboxes and messages',
      'every person who signs in to this workspace, their sessions and every API key'
    ],
    kept: 'only the billing documents we must keep for tax (the plan you were on, its price history and payment records). They are detached from your workspace name; nothing else survives.',
    confirmLabel: 'Delete permanently',
    busyLabel: 'Deleting',
    done: 'Your account and its data have been deleted. Billing documents kept for tax were retained. You cannot sign in with this address again.'
  }
};

var DANGER_KIND = 'close';

function dangerDialog(kind) {
  const a = DANGER_ACTIONS[kind];
  if (!a) return;
  DANGER_KIND = kind;
  showModal(a.title,
    '<p style="margin:0 0 10px">' + a.intro + '</p>' +
    '<p style="margin:0 0 4px"><strong>What is deleted</strong></p>' +
    '<ul style="margin:0 0 12px 18px;color:var(--text-secondary)">' +
      a.deleted.map(function (x) { return '<li>' + x + '</li>'; }).join('') +
    '</ul>' +
    '<p style="margin:0 0 14px"><strong>What is kept:</strong> ' + a.kept + '</p>' +
    '<div class="form-group"><label for="dangerPw">Your password (proves it is you)</label>' +
      '<input type="password" id="dangerPw" autocomplete="current-password" data-ops="danger-password" oninput="dangerArmCheck()"></div>' +
    '<div class="form-group"><label for="dangerWord">Type ' + a.word + ' to confirm</label>' +
      '<input type="text" id="dangerWord" autocomplete="off" placeholder="' + a.word + '" data-ops="danger-word" oninput="dangerArmCheck()"></div>' +
    '<p id="dangerMsg" role="status" style="margin:0;font-size:13px"></p>',
    '<button type="button" class="btn btn-ghost" data-ops="danger-cancel" onclick="closeModal()">Cancel</button>' +
    '<button type="button" class="btn btn-primary" id="dangerConfirm" data-ops="danger-confirm" disabled onclick="dangerSubmit()" ' +
      'style="background:#dc2626;border-color:#dc2626;opacity:.6">' + a.confirmLabel + '</button>');
  const pw = document.getElementById('dangerPw');
  if (pw) pw.focus();
}

// The red confirm stays DISABLED until a password AND the exact word are present — a stray click on
// a destructive control must do nothing. The server re-checks both, so this is only the mirror.
function dangerArmCheck() {
  const a = DANGER_ACTIONS[DANGER_KIND];
  const pw = document.getElementById('dangerPw');
  const w = document.getElementById('dangerWord');
  const b = document.getElementById('dangerConfirm');
  if (!a || !pw || !w || !b) return;
  const ok = pw.value.length > 0 && w.value.trim() === a.word;
  b.disabled = !ok;
  b.style.opacity = ok ? '1' : '.6';
}

async function dangerSubmit() {
  const a = DANGER_ACTIONS[DANGER_KIND];
  const pwEl = document.getElementById('dangerPw');
  const wordEl = document.getElementById('dangerWord');
  const btn = document.getElementById('dangerConfirm');
  const msgEl = document.getElementById('dangerMsg');
  function say(text, colour) {
    if (!msgEl) return;
    msgEl.textContent = text || '';
    msgEl.style.color = colour || 'var(--text-secondary)';
  }
  if (!a) return;
  const pw = pwEl ? pwEl.value : '';
  const word = wordEl ? wordEl.value.trim() : '';
  if (!pw) { say('Enter your password', '#dc2626'); return; }
  if (word !== a.word) { say('Type ' + a.word + ' in the box to confirm', '#dc2626'); return; }
  if (btn) { btn.disabled = true; btn.textContent = a.busyLabel + '…'; }
  say(a.busyLabel + '…');
  try {
    const res = await fetch(a.endpoint, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + STATE.token },
      body: JSON.stringify({ password: pw, confirm: word })
    });
    let d = {};
    try { d = await res.json(); } catch (_) {}
    if (!res.ok) {
      // Boolean `error` flag first renders as "true"; read strings only (same rule as doLogin).
      const pick = d && [d.message, d.error].find(function (v) { return typeof v === 'string' && v.trim(); });
      throw new Error(pick || ('HTTP ' + res.status));
    }
    let done = a.done;
    if (DANGER_KIND === 'erase') done = 'Your account and its data were deleted on ' + new Date().toLocaleString() + '. Billing documents kept for tax were retained. You cannot sign in with this address again.';
    closeModal();
    // The session is over either way (erase destroys the user row; close moves its session line), so
    // drop the local token WITHOUT waiting for a round trip, then state what happened on the plain
    // sign-in screen — the customer must never be left guessing.
    logout(true);
    const errEl = document.getElementById('loginError');
    if (errEl) { errEl.textContent = done; errEl.style.display = 'block'; }
    toast(DANGER_KIND === 'erase' ? 'Account and data deleted' : 'Plan cancelled', 'success');
  } catch (e) {
    say((e && e.message) || 'Could not complete this action', '#dc2626');
    if (btn) { btn.textContent = a.confirmLabel; }
    dangerArmCheck();
  }
}

// ========== TEAM SEATS (POST /api/auth/team/invite, GET /api/auth/team/members) ==========
// kanban t_5f314e9a: a teammate is a REAL login into this account. The owner types an address, the
// server generates the password and emails it, and the person signs in to the shared inbox. The
// roster below is the same list the Inbox's "Assign to" picker reads, so the two screens cannot
// describe different teams.
async function loadTeamMembers() {
  var wrap = document.getElementById('teamPeopleWrap');
  if (!wrap) return;
  try {
    var d = await API.get('/auth/team/members');
    wrap.innerHTML = teamPeopleHtml(d);
  } catch (e) {
    wrap.innerHTML = card('People in this account',
      '<p style="color:var(--danger,#f66);margin:0">Could not load your team: ' + escapeHtml(e.message) + '</p>');
  }
}

function teamPeopleHtml(d) {
  var members = (d && d.members) || [];
  var seats = (d && d.seats) || {};
  var canManage = !!(d && d.can_manage);
  var limit = (seats.limit === null || seats.limit === undefined) ? null : Number(seats.limit);
  var used = Number(seats.used || 0);
  var seatLine = (limit === null)
    ? used + ' active ' + (used === 1 ? 'person' : 'people') + ' — your plan does not cap the number of seats.'
    : used + ' of ' + limit + ' ' + (limit === 1 ? 'seat' : 'seats') + ' used';
  if (!members.length) {
    return card('People in this account', '<div class="empty-state"><div class="empty-icon">👥</div>' +
      '<h3>Nobody here yet</h3><p>Add your first teammate with the form above.</p></div>');
  }
  var now = Date.now();
  var body = members.map(function (m) {
    var added = m.joined_at ? fmtTeamDate(m.joined_at) : '—';
    var via = m.invited_by ? ('invited by ' + m.invited_by) : 'owner of the account';
    var state = m.is_active === false
      ? '<span style="color:var(--text-muted)">Removed</span>'
      : '<span style="color:var(--success,#34d399)">Active</span>';
    var warn = m.password_undelivered
      ? '<div style="font-size:.75rem;color:var(--warning,#fbbf24)">The set-password link email did not go out, so this person has no way in yet.' +
        (canManage && m.is_active !== false && !m.is_owner && !m.is_me
          ? ' <button class="btn btn-ghost btn-xs" style="margin-left:4px" onclick="resendSeatLogin(\'' + escapeHtmlAttr(String(m.id)) + '\',\'' + escapeHtmlAttr(m.email || '') + '\',this)">Send them a new link</button>'
          : ' Ask them to use "Forgot password".') +
        '</div>'
      : '';
    var action = '';
    if (canManage && m.is_active !== false) {
      action = (m.is_owner || m.is_me)
        ? '<span style="color:var(--text-muted);font-size:.8rem">' + (m.is_owner ? 'Owner' : 'You') + '</span>'
        : '<button class="btn btn-ghost btn-xs" onclick="removeTeammate(\'' + escapeHtmlAttr(String(m.id)) + '\',\'' + escapeHtmlAttr(m.email || '') + '\')">Remove access</button>';
    }
    return '<tr>' +
      '<td><strong>' + escapeHtml(m.name || m.email || '—') + '</strong>' +
        (m.is_owner ? ' <span style="font-size:.72rem;color:var(--text-muted)">owner</span>' : '') + warn + '</td>' +
      '<td>' + escapeHtml(m.email || '—') + '</td>' +
      '<td>' + escapeHtml(roleLabel(m.role)) + '</td>' +
      '<td>' + escapeHtml(added) + '<div style="font-size:.72rem;color:var(--text-muted)">' + escapeHtml(via) + '</div></td>' +
      '<td>' + state + '</td>' +
      '<td>' + action + '</td>' +
    '</tr>';
  }).join('');
  return card('People in this account — ' + seatLine,
    '<div class="table-wrap"><table><thead><tr><th>Name</th><th>Email</th><th>Role</th><th>Added</th><th>Status</th><th></th></tr></thead>' +
    '<tbody>' + body + '</tbody></table></div>' +
    '<p style="color:var(--text-secondary);font-size:.8rem;margin:10px 0 0">Removing somebody takes their access away and puts their conversations and inboxes back in the workspace. Nothing is deleted.</p>');
}

// A SEAT WHOSE PASSWORD MAIL NEVER WENT OUT (kanban follow-up to t_d841df4f). The roster already
// said "the password email did not go out" and then left the owner with advice; the one thing an
// owner can actually do from here is send the app's own one-hour reset link to that address, which
// is the same route the login page's "Forgot password" uses (POST /api/auth/forgot-password).
// The warning stays on the row afterwards on purpose: the latch records that the ORIGINAL mail
// failed, and this press cannot prove the new one was delivered — so the sentence must not become
// "all good" on a hopeful click. The server's own reply is what gets shown, never a promise we
// invented.
async function resendSeatLogin(id, email, btn) {
  if (!email) { toast('That seat has no address to send a link to.', 'error'); return; }
  if (btn && btn.disabled) return;
  var label = btn ? btn.textContent : '';
  if (btn) { btn.disabled = true; btn.textContent = 'Sending…'; }
  try {
    var r = await API.post('/auth/forgot-password', { email: email });
    var msg = (r && (r.message || r.detail)) || 'If that address is registered, a one-hour sign-in link is on its way.';
    toast(msg, 'success');
    if (btn) btn.textContent = 'Link sent — send another';
  } catch (e) {
    toast('The link could not be sent: ' + ((e && e.message) || e), 'error');
    if (btn) btn.textContent = label;
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function inviteTeammate() {
  if (!canManageTeam()) { toast('Only the owner or an admin can add teammates', 'error'); return; }
  var emailEl = document.getElementById('teamEmail');
  var nameEl = document.getElementById('teamName');
  var roleEl = document.getElementById('teamRole');
  var msg = document.getElementById('teamInviteMsg');
  var btn = document.getElementById('teamInviteBtn');
  var email = ((emailEl && emailEl.value) || '').trim();
  if (!email) { showTeamMsg('Type their email address first.', false); return; }
  if (btn) { btn.disabled = true; btn.textContent = 'Sending…'; }
  try {
    var d = await API.post('/auth/team/invite', {
      email: email,
      name: (nameEl && nameEl.value || '').trim() || null,
      role: (roleEl && roleEl.value) || 'member'
    });
    showTeamMsg(d.message || 'Invitation sent.', true);
    if (emailEl) emailEl.value = '';
    if (nameEl) nameEl.value = '';
    await loadTeamMembers();
  } catch (e) {
    // A 402 is the plan's seat ceiling and carries the whole sentence (which plan adds seats, what
    // it costs). Show it as written — it is the upsell, not an error string.
    showTeamMsg(e.message, false);
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = 'Send the invitation'; }
  }
}

function showTeamMsg(text, ok) {
  var box = document.getElementById('teamInviteMsg');
  if (!box) return;
  box.style.display = 'block';
  box.style.color = ok ? 'var(--success,#34d399)' : 'var(--danger,#f66)';
  box.textContent = text || '';
}

async function removeTeammate(id, email) {
  if (!canManageTeam()) { toast('Only the owner or an admin can remove a teammate', 'error'); return; }
  if (!confirmThen('Remove ' + (email || 'this person') + ' from the account?\n\n' +
    'They will not be able to sign in any more. Their conversations and inboxes come back to the ' +
    'account and nothing is deleted.')) return;
  try {
    var d = await API.del('/auth/team/members/' + id);
    var un = (d && d.unassigned) || {};
    var extra = [];
    if (Number(un.conversations || 0)) extra.push(Number(un.conversations) + ' conversation' + (Number(un.conversations) === 1 ? '' : 's') + ' back in the inbox');
    if (Number(un.mailboxes || 0)) extra.push(Number(un.mailboxes) + ' inbox' + (Number(un.mailboxes) === 1 ? '' : 'es') + ' unassigned');
    toast((d && d.message) || 'Access removed', 'success');
    if (extra.length) toast(extra.join(' · '), 'info');
    await loadTeamMembers();
  } catch (e) {
    toast('Could not remove them: ' + e.message, 'error');
  }
}
window.inviteTeammate = inviteTeammate;
window.removeTeammate = removeTeammate;
window.loadTeamMembers = loadTeamMembers;

async function createInvite() {
  if (!canManageTeam()) { toast('Only the owner or an admin can invite teammates', 'error'); return; }
  const sel = document.getElementById('inviteRole');
  const role = sel ? sel.value : 'member';
  const btn = document.getElementById('inviteBtn');
  if (btn) { btn.disabled = true; btn.textContent = 'Creating…'; }
  try {
    const d = await API.post('/auth/invite', { role: role });
    const full = window.location.origin + (d.invite_url || ('/auth/register?invite_token=' + d.invite_token));
    const inp = document.getElementById('inviteUrl');
    if (inp) inp.value = full;
    const box = document.getElementById('inviteResult');
    if (box) box.style.display = 'block';
    // The server answers with the STORED enum ('member'/'admin' — src/auth/handlers.rs::create_invite
    // binds the column value). The Role select two lines up reads "Member — day-to-day CRM access",
    // so the raw word in the toast was the one place this screen named a role as its database value.
    toast('Invite link created — ' + roleLabel(d.role || role) + ', expires in ' + (d.expires_in_days || 7) + ' days', 'success');
    loadInvites();
  } catch (e) {
    toast('Could not create the invite: ' + e.message, 'error');
  } finally {
    if (btn) { btn.disabled = false; btn.textContent = '➕ Create invite link'; }
  }
}

function copyInviteUrl() {
  const inp = document.getElementById('inviteUrl');
  if (!inp || !inp.value) return;
  inp.focus();
  inp.select();
  const done = () => toast('Invite link copied — send it to your teammate', 'success');
  try {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(inp.value).then(done, () => { document.execCommand('copy'); done(); });
    } else if (document.execCommand('copy')) { done(); }
  } catch (e) { /* the selection is left in place as the manual fallback */ }
}

async function loadInvites() {
  const wrap = document.getElementById('invitesWrap');
  if (!wrap) return;
  if (!canManageTeam()) { wrap.innerHTML = ''; return; }
  try {
    const d = await API.get('/auth/invites');
    wrap.innerHTML = invitesTable((d && d.invites) || []);
  } catch (e) {
    wrap.innerHTML = card('Invites', '<p style="color:var(--danger,#f66);margin:0">Could not load invites: ' + escapeHtml(e.message) + '</p>');
  }
}

function invitesTable(rows) {
  if (!rows.length) {
    return card('Invites', '<div class="empty-state"><div class="empty-icon">📨</div><h3>No invites yet</h3>' +
      '<p>Create one above — the link is what lets a teammate join this account.</p></div>');
  }
  const now = Date.now();
  const body = rows.map(r => {
    const exp = r.expires_at ? new Date(r.expires_at).getTime() : 0;
    const state = r.accepted ? '<span style="color:var(--success,#34d399)">Accepted</span>'
      : (exp && exp < now ? '<span style="color:var(--text-muted)">Expired</span>'
                          : '<span style="color:var(--accent,#38bdf8)">Pending</span>');
    return '<tr>' +
      '<td>' + escapeHtml(roleLabel(r.role || 'member')) + '</td>' +
      '<td>' + state + '</td>' +
      '<td>' + escapeHtml(fmtTeamDate(r.expires_at)) + '</td>' +
      '<td>' + escapeHtml(fmtTeamDate(r.created_at)) + '</td>' +
      '<td><code style="font-size:.72rem">' + escapeHtml(String(r.token || '').slice(0, 8)) + '…</code></td>' +
    '</tr>';
  }).join('');
  return card('Invites',
    '<div class="table-wrap"><table><thead><tr><th>Role</th><th>Status</th><th>Expires</th><th>Created</th><th>Token</th></tr></thead>' +
    '<tbody>' + body + '</tbody></table></div>');
}

function fmtTeamDate(v) { return v ? new Date(v).toLocaleString() : '—'; }

// ========== INIT ==========
window.addEventListener('DOMContentLoaded', () => {
  // Invite landing: POST /api/auth/invite returns /auth/register?invite_token=<uuid>. That path is
  // routed to /login BY NGINX (sites/coreswift.conf: `location = /auth/register`, added 2026-11-10)
  // because there is no /auth/register file here and try_files answered it 404 — measured live, so
  // this shell never loaded for an invite link at all. The guard below still covers an invite_token
  // that reaches the shell by any other route (an old bookmark, a hand-edited link).
  const landingInvite = new URLSearchParams(window.location.search).get('invite_token');
  if (landingInvite && !localStorage.getItem('crm_token')) {
    window.location.replace('/login?invite_token=' + encodeURIComponent(landingInvite));
    return;
  }
  const token = localStorage.getItem('crm_token');
  const userStr = localStorage.getItem('crm_user');
  if (token && userStr) {
    try {
      STATE.token = token;
  csSyncSessionCookie(token);
      STATE.user = JSON.parse(userStr);
      showApp();
      reconcileSession();
    } catch(e) {
      logout(true);
    }
  } else if (token) {
    // A TOKEN WITH NO CACHED PROFILE IS A LIVE SESSION, NOT A SIGNED-OUT ONE (2026-11-29).
    // This branch used to be absent: the boot asked localStorage only, so a browser that had lost
    // the cached blob — a partial site-data clear that kept crm_token, a crm_user written by an
    // older build, an evicted key — was shown the sign-in screen while its token was still valid,
    // and the customer had to dig out the password we emailed at signup. The SERVER is the
    // authority on who the token belongs to; only a 401 ends the session.
    resumeFromServer(token);
  }
  // Dismiss banner if it was dismissed
  if (localStorage.getItem('crm_banner_dismissed')) {
    document.getElementById('upgradeBanner').classList.add('dismissed');
  }
});

// Close dropdown on outside click
document.addEventListener('click', e => {
  if (!e.target.closest('.dropdown')) {
    document.getElementById('userMenu').classList.remove('show');
    document.getElementById('wsMenu').classList.remove('show');
  }
});

// ===== KEYBOARD SHORTCUTS (added 2026-08-21) =====
// Gmail-style navigation. ? = help. g + key = go to tab. single keys = quick actions.
(function () {
  if (window.__crmShortcutsInstalled) return;
  window.__crmShortcutsInstalled = true;

  var pendingG = null; // 'g' two-key navigation buffer
  var gTimer = null;

  // key -> { desc, fn }
  var NAV = {
    d: { desc: 'g d  → Dashboard', tab: 'dashboard' },
    c: { desc: 'g c  → Contacts', tab: 'contacts' },
    o: { desc: 'g o  → Companies', tab: 'companies' },
    p: { desc: 'g p  → Pipelines & Deals', tab: 'pipelines' },
    m: { desc: 'g m  → Campaigns', tab: 'campaigns' },
    l: { desc: 'g l  → Lists', tab: 'lists' },
    a: { desc: 'g a  → Analytics', tab: 'analytics' },
    r: { desc: 'g r  → Rules', tab: 'rules' },
    t: { desc: 'g t  → Tags', tab: 'tags' },
    s: { desc: 'g s  → Lead Scoring', tab: 'lead-scoring' },
    e: { desc: 'g e  → Library · Email templates', tab: 'email-templates' },
    i: { desc: 'g i  → Messages', tab: 'messages' },
    n: { desc: 'g n  → Notifications', tab: 'notifications' },
    x: { desc: 'g x  → Telnyx SMS/Voice', tab: 'telnyx' },
    k: { desc: 'g k  → Support Tickets', tab: 'tickets' },
    b: { desc: 'g b  → Shared Inbox', tab: 'inbox' },
    v: { desc: 'g v  → Email Domains & Sending', tab: 'email-settings' },
    y: { desc: 'g y  → Calendar', tab: 'calendar' },
    u: { desc: 'g u  → Bookings', tab: 'bookings' },
    q: { desc: 'g q  → AI Assistant', tab: 'ai-assistant' },
    g: { desc: 'g g  → Tracked Links', tab: 'tracked-links' },
    h: { desc: 'g h  → Library · Checklists', tab: 'checklists' },
    w: { desc: 'g w  → Round Robin', tab: 'round-robin' },
    f: { desc: 'g f  → Profile', tab: 'profile' },
    z: { desc: 'g z  → Integration Center', tab: 'integrations' }
  };

  // single-key quick actions
  var ACTIONS = {
    c: { desc: 'c  → New Contact', fn: function () { showAddContactModal(); } },
    o: { desc: 'o  → New Company', fn: function () { showAddCompanyModal(); } },
    d: { desc: 'd  → New Deal', fn: function () { plQuickDeal(); } },
    l: { desc: 'l  → New List', fn: function () { switchTab('lists'); lsNewList(); } },
    t: { desc: 't  → New Tag', fn: function () { switchTab('tags'); tgNewTag(); } },
    k: { desc: 'k  → New Ticket', fn: function () { showAddTicketModal(); } },
    m: { desc: 'm  → Compose Message', fn: function () { showComposeModal(); } },
    p: { desc: 'p  → New Campaign', fn: function () { switchTab('campaigns'); cmNewCampaign(); } },
    e: { desc: 'e  → New Email Template', fn: function () { showAddTemplateModal(); } }
  };

  function isTyping(el) {
    if (!el) return false;
    var tag = (el.tagName || '').toLowerCase();
    var editable = el.isContentEditable || el.getAttribute && el.getAttribute('contenteditable') === 'true';
    return tag === 'input' || tag === 'textarea' || tag === 'select' || editable;
  }

  function modalOpen() {
    var el = document.getElementById('modalContainer');
    return !!(el && el.innerHTML && el.innerHTML.trim() !== '');
  }

  function clearG() { pendingG = null; if (gTimer) { clearTimeout(gTimer); gTimer = null; } }

  function toastShortcuts(list) {
    var rows = list.map(function (it) {
      var k = it.desc.split('→')[0].trim();
      var label = it.desc.indexOf('→') > -1 ? it.desc.split('→')[1].trim() : it.desc;
      return '<div class="shortcut-row" style="display:flex;justify-content:space-between;gap:20px;padding:6px 0;border-bottom:1px solid var(--border,#eee)">' +
        '<span style="color:var(--muted,#666)">' + escapeHtml(label) + '</span>' +
        '<code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">' + escapeHtml(k) + '</code></div>';
    }).join('');
    showModal('⌨️ Keyboard Shortcuts',
      '<div style="font-size:13px;max-height:60vh;overflow:auto">' + rows +
      '<div class="shortcut-row" style="padding:6px 0;border-bottom:1px solid var(--border,#eee)"><span style="color:var(--muted,#666)">Help — all shortcuts</span><code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">?</code></div>' +
      '<div class="shortcut-row" style="padding:6px 0"><span style="color:var(--muted,#666)">Close / cancel</span><code style="background:var(--bg,#f3f4f6);padding:2px 8px;border-radius:4px;font-weight:600;white-space:nowrap">Esc</code></div>' +
      '</div>',
      '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
  }

  function focusSearch() {
    var first = document.querySelector('#tabPanels input[type="search"], #tabPanels input[placeholder*="earch"], #tabPanels input[placeholder*="Search"]');
    if (first) { first.focus(); return true; }
    return false;
  }

  document.addEventListener('keydown', function (e) {
    // Always allow Escape to close modal / clear g-buffer
    if (e.key === 'Escape') { clearG(); closeModal(); return; }

    if (isTyping(e.target)) return; // never hijack while typing

    // handle 'g' prefix
    if (pendingG) {
      var k2 = (e.key || '').toLowerCase();
      if (e.key === 'Escape' || e.key === '?' || e.key === 'g') { clearG(); }
      else if (NAV[k2]) {
        e.preventDefault(); e.stopPropagation();
        clearG();
        if (STATE && STATE.user) { switchTab(NAV[k2].tab); }
      } else { clearG(); return; }
      return;
    }

    var key = (e.key || '').toLowerCase();
    var ctrl = e.ctrlKey || e.metaKey;

    // '?' help
    if (e.key === '?' || (e.shiftKey && key === '/')) {
      e.preventDefault();
      toastShortcuts(Object.keys(NAV).map(function (k) { return NAV[k]; }).concat(
        Object.keys(ACTIONS).map(function (k) { return ACTIONS[k]; })));
      return;
    }

    // '/' global search (non-shift)
    if (key === '/' && !e.shiftKey && !ctrl) {
      e.preventDefault();
      if (!focusSearch()) toastShortcuts([{ desc: 'No search box on this tab' }]);
      return;
    }

    // step through modal actions
    if (modalOpen()) return;

    if (key === 'g') {
      e.preventDefault(); pendingG = 'g';
      if (gTimer) clearTimeout(gTimer);
      gTimer = setTimeout(clearG, 1200);
      return;
    }

    if (!ctrl && ACTIONS[key]) {
      e.preventDefault();
      ACTIONS[key].fn();
    }
  });
})();

function wsCanManage() {
  const r = (STATE.user && STATE.user.role) || '';
  return ['owner', 'account_owner', 'admin', 'agency_admin', 'impersonated'].indexOf(r) >= 0;
}

async function wsSwitch(idx) {
  const w = WS.items[idx];
  if (!w || WS.busy) return;
  WS.busy = true;
  try {
    const d = await API.post('/workspaces/' + w.id + '/switch', {});
    const tok = d.access_token || d.token;
    if (!tok) throw new Error('No token returned');
    STATE.token = tok;
  csSyncSessionCookie(tok);
    localStorage.setItem('crm_token', tok);
    const ws = d.workspace || w;
    try { localStorage.setItem('crm_workspace', JSON.stringify(ws)); } catch (e) {}
    toast('Switched to ' + (ws.name || w.name), 'success');
    window.location.reload();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not switch workspace', 'error');
  } finally { WS.busy = false; }
}

// A new workspace is named in the console's own dialog, not a browser prompt() (t_9d56667e).
async function wsAdd() {
  if (WS.busy) return;
  showModal('New workspace',
    '<p class="config-desc">A workspace keeps its own contacts, deals, bookings and mail. You switch between them from the header.</p>' +
    '<div class="form-group"><label for="wsNewName">Name for the new workspace</label>' +
    '<input type="text" id="wsNewName" maxlength="80" placeholder="e.g. Miami office"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wsCreate()">Create workspace</button>');
  const el = document.getElementById('wsNewName');
  if (el) el.focus();
}

async function wsCreate() {
  if (WS.busy) return;
  const el = document.getElementById('wsNewName');
  const name = ((el && el.value) || '').trim();
  if (!name) { toast('Give the workspace a name first.', 'error'); if (el) el.focus(); return; }
  WS.busy = true;
  try {
    await API.post('/workspaces', { name: name });
    closeModal();
    toast('Workspace added', 'success');
    await loadWorkspaces();
    renderWsMenu();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not add the workspace.', 'error');
  } finally { WS.busy = false; }
}

// Renaming a workspace happens in the console's own dialog (t_9d56667e), prefilled with its name.
function wsRename(idx) {
  const w = WS.items[idx];
  if (!w || WS.busy) return;
  showModal('Rename workspace',
    '<div class="form-group"><label for="wsRenameName">New name for this workspace</label>' +
    '<input type="text" id="wsRenameName" maxlength="80" value="' + escapeHtmlAttr(String(w.name || '')) + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="wsRenameSave(' + Number(idx) + ')">Save name</button>');
  const el = document.getElementById('wsRenameName');
  if (el) { el.focus(); if (el.select) el.select(); }
}

async function wsRenameSave(idx) {
  const w = WS.items[idx];
  if (!w || WS.busy) return;
  const el = document.getElementById('wsRenameName');
  const name = ((el && el.value) || '').trim();
  if (!name) { toast('Give the workspace a name first.', 'error'); if (el) el.focus(); return; }
  if (name === w.name) { closeModal(); return; }
  WS.busy = true;
  try {
    await API.patch('/workspaces/' + w.id, { name: name });
    closeModal();
    toast('Workspace renamed', 'success');
    await loadWorkspaces();
    renderWsMenu();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not rename the workspace.', 'error');
  } finally { WS.busy = false; }
}

async function wsMakeDefault(idx) {
  const w = WS.items[idx];
  if (!w || WS.busy) return;
  WS.busy = true;
  try {
    await API.post('/workspaces/' + w.id + '/default', {});
    toast('Default workspace changed', 'success');
    await loadWorkspaces();
    renderWsMenu();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not change the default workspace', 'error');
  } finally { WS.busy = false; }
}

async function wsDelete(idx) {
  const w = WS.items[idx];
  if (!w || WS.busy) return;
  if (!confirmThen('Delete "' + w.name + '"? An account must always keep at least one workspace.')) return;
  WS.busy = true;
  try {
    await API.del('/workspaces/' + w.id);
    toast('Workspace deleted', 'success');
    await loadWorkspaces();
    renderWsMenu();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not delete workspace', 'error');
  } finally { WS.busy = false; }
}

async function wsLoadBusinesses() {
  const el = document.getElementById('wsBizList');
  if (!el) return;
  try {
    const d = await API.get('/account');
    const list = (d && d.accounts) ? d.accounts : [];
    WS.biz = list;
    if (!list.length) {
      el.innerHTML = '<span style="font-size:.8rem;color:var(--text-secondary)">No businesses</span>';
      return;
    }
    el.innerHTML = list.map(function (a, i) {
      return '<button class="dropdown-item" style="text-align:left" onclick="wsSwitchBusiness(' + i + ')">' + escapeHtml(a.name) + '</button>';
    }).join('');
  } catch (e) {
    el.innerHTML = '<span style="font-size:.8rem;color:var(--text-secondary)">Could not load businesses</span>';
  }
}

async function wsSwitchBusiness(idx) {
  const a = WS.biz[idx];
  if (!a || WS.busy) return;
  WS.busy = true;
  try {
    const d = await API.post('/admin/impersonate', { tenant_id: a.id });
    const tok = d.impersonation_token || d.access_token;
    if (!tok) throw new Error('No token returned');
    STATE.token = tok;
  csSyncSessionCookie(tok);
    localStorage.setItem('crm_token', tok);
    localStorage.removeItem('crm_workspace');
    window.location.reload();
  } catch (e) {
    toast((e && e.message) ? e.message : 'Could not switch business', 'error');
  } finally { WS.busy = false; }
}

// ---------------------------------------------------------------- AUDIT LOG
// Rows are GET /api/audit (tenant-scoped, newest first). The CSV is built from exactly the rows this
// panel read, so pressing Export can never produce a file the screen did not show.
//
// WHAT A ROW CHANGED, in words. Every trail row carries a `changes` document, and the delete paths
// record the record's own name there (contacts: name + email; companies / lists / tags / pipelines /
// deals: name) — deliberately read BEFORE the delete, because afterwards there is no row left to
// look it up. Without this column the panel named a record only by an 8-character id, so
// "contact.deleted" could not be acted on; that was a screen that looked complete and told nobody
// which record went.
function auditRecord(r) {
  var c = r && r.changes;
  if (typeof c === 'string') { try { c = JSON.parse(c); } catch (_) { return c; } }
  if (!c || typeof c !== 'object') return '';
  var name = c.name || c.subject || c.plan_slug || '';
  var extra = (c.email && String(c.email) !== String(name)) ? ' \u2014 ' + c.email : '';
  if (!name && c.value !== undefined && c.value !== null) name = '$' + c.value;
  return name ? String(name) + extra : Object.keys(c).slice(0, 4).join(', ');
}
let AUDIT_ROWS = [];
async function loadAuditTab() {
  const el = document.getElementById('auditContent');
  if (!el) return;
  try {
    const res = await API.get('/audit?per_page=100');
    const rows = famList(res, 'logs');
    AUDIT_ROWS = rows;
    el.innerHTML = dataTable(['When', 'Action', 'Entity', 'Record', 'By', 'IP', ''], 
      rows.map(function (r) {
        return [r.created_at ? new Date(r.created_at).toLocaleString() : '\u2014',
          fh(r.action), fh(r.entity_type), fh(auditRecord(r)),
          fh(r.user_id ? String(r.user_id).slice(0, 8) : 'the platform'),
          fh(r.ip_address),
          '<button type="button" class="btn btn-ghost btn-xs" data-audit-view="' + escapeHtmlAttr(String(r.id || '')) + '">View</button>'];
      }), 'Nothing recorded for this account yet \u2014 entries appear as people change things.');
  } catch (e) {
    el.innerHTML = '<div class="card"><div class="card-body"><div class="empty-state">' +
      '<div class="empty-icon">\u26a0\ufe0f</div><h3>Could not read the audit trail</h3><p>' +
      escapeHtml((e && e.message) || String(e)) + '</p></div></div></div>';
  }
}

// One entry, in full: the changes JSON is the reason this route exists — the list column shows only
// the record's name, and "what exactly changed" is the question an audit trail is opened to answer.
async function auditView(id) {
  if (!id) { toast('That entry has no id', 'error'); return; }
  let entry = null;
  try {
    entry = await API.get('/audit/' + encodeURIComponent(id));
  } catch (e) {
    toast('Could not open the entry: ' + (e.message || e), 'error');
    return;
  }
  if (!entry) { toast('That entry is gone', 'error'); return; }
  let changes = entry.changes;
  if (typeof changes === 'string') { try { changes = JSON.parse(changes); } catch (_) {} }
  const pretty = (changes && typeof changes === 'object') ? JSON.stringify(changes, null, 2) : (changes || 'Nothing recorded for this entry.');
  showModal('Audit entry',
    '<div class="form-group"><label>When</label><div>' + escapeHtml(entry.created_at ? new Date(entry.created_at).toLocaleString() : '\u2014') + '</div></div>' +
    '<div class="form-group"><label>Action</label><div><strong>' + escapeHtml(entry.action || '\u2014') + '</strong> on ' + escapeHtml(entry.entity_type || '\u2014') + '</div></div>' +
    '<div class="form-group"><label>Record</label><div>' + escapeHtml(entry.entity_id || '\u2014') + (auditRecord(entry) ? ' \u2014 ' + escapeHtml(auditRecord(entry)) : '') + '</div></div>' +
    '<div class="form-group"><label>By</label><div>' + escapeHtml(entry.user_id || 'the platform') + (entry.ip_address ? ' from ' + escapeHtml(entry.ip_address) : '') + '</div></div>' +
    '<div class="form-group"><label>What changed</label><pre style="white-space:pre-wrap;max-height:320px;overflow:auto;font-size:12px;margin:0">' + escapeHtml(pretty) + '</pre></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
}

document.addEventListener('click', function (ev) {
  const b = ev.target && ev.target.closest ? ev.target.closest('[data-audit-view]') : null;
  if (!b) return;
  ev.preventDefault();
  auditView(b.getAttribute('data-audit-view'));
});
function auditExportCsv() {
  if (!AUDIT_ROWS.length) { toast('Nothing to export yet', 'error'); return; }
  // `changes` rides along: the name of what was removed lives nowhere else once the row is gone.
  const cols = ['created_at', 'action', 'entity_type', 'entity_id', 'changes', 'user_id', 'ip_address'];
  const esc = function (v) {
    if (v && typeof v === 'object') { try { v = JSON.stringify(v); } catch (_) { v = String(v); } }
    v = (v === null || v === undefined) ? '' : String(v);
    return '"' + v.replace(/"/g, '""') + '"';
  };
  const csv = [cols.join(',')].concat(AUDIT_ROWS.map(function (r) {
    return cols.map(function (c) { return esc(r[c]); }).join(',');
  })).join('\n');
  const url = URL.createObjectURL(new Blob([csv], { type: 'text/csv' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = 'audit-log-' + new Date().toISOString().slice(0, 10) + '.csv';
  document.body.appendChild(a); a.click(); a.remove(); URL.revokeObjectURL(url);
  toast('Exported ' + AUDIT_ROWS.length + (AUDIT_ROWS.length === 1 ? ' entry' : ' entries'), 'success');
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['profile'] = () => {
    // The form is filled by the loader (TAB_LOADERS['profile'] -> loadProfileTab) because a
    // renderer runs BEFORE its HTML is in the document. The NAME, COMPANY and LEVEL shown here all
    // come from GET /api/profile — `plan_name` is the tenant's REAL plan, resolved from its own
    // plan row, never a literal like the word "User".
    return pageHeader('Profile', 'Your account details, picture and sign-in') +
      // Bottom padding reserves room for any fixed floor element (cookie banner / guide bubble) so
      // the LAST control on the page stays clear and hittable on a first visit. No z-index games.
      '<div id="profileWrap" style="padding-bottom:96px"><div class="loading-wrap"><div class="spinner"></div> Loading your profile...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['users'] = () => {
    // Read-only on purpose: there is no platform route that creates a user in an arbitrary
    // account, and the old "+ Add User" button faked one with a modal that toasted success and sent
    // nothing. People join an account through that account's own invite flow.
    //
    // PORTFOLIO COMPANIES ARE NOT HERE BY DEFAULT (David, 2026-11-21): they are a separate
    // population with their own screen, and mixing them in meant scrolling past every customer to
    // find one. The toggle brings them back for anyone who wants the whole platform in one table.
    return pageHeader('Users', 'The people on the platform, with the account they belong to',
        '<div style="display:flex;flex-wrap:wrap;align-items:center;gap:12px">' +
        // SEARCH (2026-12-02). GET /api/admin/users grew `q` on 2026-11-25 because scrolling
        // through a fixed page of 50 to find one person was the owner's complaint — and no screen
        // ever sent it. The server matches name, email and workspace name, and answers the
        // FILTERED total beside the rows.
        '<input type="text" id="usersSearch" value="' + escapeHtmlAttr(USERS_Q) + '"' +
        ' placeholder="Search name, email or account"' +
        ' oninput="csUsersSearch(this.value)"' +
        ' style="padding:8px 10px;border:1px solid var(--border,#333);border-radius:6px;background:var(--bg-secondary,#111);color:inherit;font-size:.85rem;min-width:260px">' +
        '<label style="display:inline-flex;align-items:center;gap:6px;font-size:.85rem">' +
        '<input type="checkbox" id="usersIncludePortfolio" onchange="csUsersFilterChange()"> Include portfolio companies</label>' +
        // Harness workspaces are hidden by the SERVER unless asked for. This control asks, so the
        // operator can audit them without them posing as customers.
        '<label style="display:inline-flex;align-items:center;gap:6px;font-size:.85rem">' +
        '<input type="checkbox" id="usersIncludeProbe" onchange="csUsersFilterChange()"> Include test identities</label></div>') +
    '<div id="usersCount" style="font-size:.82rem;color:var(--text-secondary);margin:2px 2px 8px"></div>' +
    '<div id="usersTable"><div class="loading-wrap"><div class="spinner"></div> Loading users...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['audit-log'] = () => pageHeader('Audit Log', 'Every change recorded for this account, newest first',
      '<button class="btn btn-secondary btn-sm" data-ops="audit-export" onclick="auditExportCsv()">Export CSV</button>') +
    '<div id="auditContent"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the audit trail...</div></div>';

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['team'] = () => {
    if (!canManageTeam()) {
      return pageHeader('Team & Invites', 'Bring your teammates into this account') +
        card('Owner or admin required',
          '<p style="color:var(--text-secondary);margin:0">You are signed in as <strong>' +
          escapeHtml(roleLabel((STATE.user && STATE.user.role) || 'member')) +
          '</strong>. Invite links and the invite list belong to the account owner or an admin. ' +
          'The API enforces the same rule, so there is nothing to manage here.</p>');
    }
    return pageHeader('Team & Invites', 'Bring your teammates into this account') +
      // ── THE REAL SECOND LOGIN (kanban t_5f314e9a) ──────────────────────────────────────────
      // David 2026-11-11, updated 2026-12-14 (fleet rule bus seq 5597): the owner invites a
      // teammate BY EMAIL; the system creates the login with no usable password and emails a
      // single-use link that chooses one. There is deliberately NO password field anywhere on
      // this card, and no password is ever emailed.
      card('Add a teammate',
        '<div style="display:flex;gap:12px;align-items:flex-end;flex-wrap:wrap">' +
          '<div style="flex:1 1 220px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Their email address</label>' +
            '<input id="teamEmail" type="email" placeholder="teammate@yourcompany.com" style="width:100%;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)"></div>' +
          '<div style="flex:1 1 200px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Their name (optional)</label>' +
            '<input id="teamName" placeholder="Jane Doe" style="width:100%;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)"></div>' +
          '<div style="flex:0 0 230px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">What they can do</label>' +
            '<select id="teamRole" style="width:100%;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)">' +
              '<option value="member">Member — the shared inbox and day-to-day work</option>' +
              '<option value="admin">Admin — full account access</option>' +
            '</select></div>' +
          '<button class="btn btn-primary" id="teamInviteBtn" onclick="inviteTeammate()">Send the invitation</button>' +
        '</div>' +
        '<p style="color:var(--text-secondary);font-size:.82rem;margin:10px 0 0">We email them a single-use link to set their own password — the link works once and expires in seven days. There is no password for them to choose here, and until they open the link the account cannot sign in. They then sign in at the normal login page and land in the shared inbox.</p>' +
        '<div id="teamInviteMsg" style="display:none;margin-top:12px;font-size:.88rem"></div>',
        'Only the owner or an admin of this account can add somebody.') +
      '<div id="teamPeopleWrap"><div class="loading-wrap"><div class="spinner"></div> Loading your team...</div></div>' +
      card('Invite a teammate with a link instead',
        '<div style="display:flex;gap:12px;align-items:flex-end;flex-wrap:wrap">' +
          '<div style="flex:0 0 250px"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Role for the new teammate</label>' +
            '<select id="inviteRole" style="width:100%;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary)">' +
              '<option value="member">Member — day-to-day CRM access</option>' +
              '<option value="admin">Admin — full account access</option>' +
            '</select></div>' +
          '<button class="btn btn-secondary" id="inviteBtn" onclick="createInvite()">➕ Create invite link</button>' +
        '</div>' +
        '<div id="inviteResult" style="display:none;margin-top:16px">' +
          '<label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Invite link &mdash; send this to your teammate</label>' +
          '<div style="display:flex;gap:8px"><input id="inviteUrl" readonly style="flex:1;padding:9px 10px;border-radius:8px;border:1px solid var(--border);background:var(--bg-secondary);color:var(--text-primary);font-size:.85rem">' +
          '<button class="btn btn-secondary" id="inviteCopyBtn" onclick="copyInviteUrl()">📋 Copy</button></div>' +
          '<p style="color:var(--text-secondary);font-size:.82rem;margin:8px 0 0">Single use, expires 7 days after creation. Opening it lets them create an account that joins this account and choose their own password.</p>' +
        '</div>', 'A link is for a teammate who would rather pick their own password; the form above is the one that emails ours.') +
      '<div id="invitesWrap"><div class="loading-wrap"><div class="spinner"></div> Loading invites...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['audit-log'] = async () => { await loadAuditTab(); };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['team'] = async () => { await loadTeamMembers(); await loadInvites(); };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['profile'] = async () => { await loadProfileTab(); };

/* tab registry entry moved out of the base literal */
// The owner's search term, kept across re-renders so the box never empties itself under the typist.
let USERS_Q = '';

// Typing re-fetches only the TABLE (not the page), so focus never leaves the box.
async function csUsersSearch(v) {
  USERS_Q = (v || '').trim();
  clearTimeout(window.__csUsersSearchT);
  window.__csUsersSearchT = setTimeout(function () { csLoadUsersTable(1, false); }, 300);
}

// A filter change starts a new query: page 1, replace (never append onto the other filter's rows).
function csUsersFilterChange() {
  csLoadUsersTable(1, false);
}

// The next page of the SAME query. Appends, so the rows already on screen (and the operator's place
// in them) are untouched.
function csUsersMore() {
  if (USERS_ACCUM.length >= USERS_TOTAL) return;
  const next = Math.floor(USERS_ACCUM.length / 50) + 1;
  csLoadUsersTable(next, true);
}

async function csLoadUsersTable(page, append) {
    // GET /api/users was never registered (404). People across all tenants live next to the
    // tenant list, under the platform-admin gate: GET /api/admin/users.
    //
    // HARNESS AND PORTFOLIO ROWS ARE THE SERVER'S DECISION (2026-12-02). The endpoint hides both
    // populations by default and offers `?include_probe=1` / `?include_portfolio=true`; the two
    // checkboxes in the page header are those two doors. This screen used to hide test identities by
    // matching the ADDRESS SHAPE, which missed a probe with a plain address and could hide a real
    // person whose address merely looked like one — and the server's own include_probe door had no
    // screen at all, so the harness rows could not be audited from here.
    //
    // PAGING (2026-12-02). `page`/`per_page` have been server features since 2026-11-25 but this list
    // asked for one fixed page of 50 and stopped: on a platform with more people than that, the rest
    // were unreachable and the caption ("137 people") sat above 50 rows. Each page appends, and the
    // caption states exactly which rows of how many are on screen.
    page = (page && page > 0) ? page : 1;
    const el = document.getElementById('usersTable');
    if (!el) return;
    try {
      const wantPortfolio = !!(document.getElementById('usersIncludePortfolio') || {}).checked;
      const wantProbe = !!(document.getElementById('usersIncludeProbe') || {}).checked;
      CS_SHOW_TEST_USERS = wantProbe;
      const d = await API.get('/admin/users?per_page=50&page=' + page
        + (wantPortfolio ? '&include_portfolio=true' : '')
        + (wantProbe ? '&include_probe=1' : '')
        + (USERS_Q ? '&q=' + encodeURIComponent(USERS_Q) : ''));
      const users = (d && d.users) || [];
      const meId = (STATE && STATE.user && STATE.user.id) || null;
      const meEmail = ((STATE && STATE.user && STATE.user.email) || '').toLowerCase();
      const rows = users.map(u => [
        escapeHtml(u.name || '—'),
        escapeHtml(u.email || '—'),
        `<span class="badge ${u.is_platform_admin?'badge-primary':'badge-muted'}">${escapeHtml(roleLabel(u.role))}${u.is_platform_admin?' · platform':''}</span>`,
        // THE PLAN THE WORKSPACE IS ON (2026-12-02). The API resolves it from the workspace's own
        // active `tenant_plans` row, so this column and Billing & Plans can never disagree. A
        // workspace with no plan row says so plainly — "no plan" grants every key, and printing a
        // guessed "Free" would state a level the customer is not on.
        (u.plan_name
          ? `<span class="badge badge-primary" title="${escapeHtmlAttr(u.plan_slug || '')}">${escapeHtml(u.plan_name)}</span>`
          : '<span class="badge badge-muted" title="this workspace has no plan row">no plan</span>'),
        escapeHtml(u.tenant_name || '—') + (u.is_portfolio ? ' <span class="badge badge-muted">portfolio</span>' : '')
          + (u.is_probe ? ' <span class="badge badge-muted">test</span>' : ''),
        escapeHtml(u.created_at ? new Date(u.created_at).toLocaleDateString() : '—'),
        // DELETE A PERSON (kanban t_d7474aee). The control says "permanently" because the API removes
        // the row; the confirm says what survives, so nobody presses it expecting a flag flip. The
        // signed-in account is not offered at all — the API refuses it with a 400, and a button that
        // can only fail must not be offered.
        (u.id && u.id !== meId && (u.email || '').toLowerCase() !== meEmail)
          ? '<button class="btn btn-ghost btn-xs" data-del-user-id="' + escapeHtml(u.id) + '"'
            + ' data-del-email="' + escapeHtml(u.email || '') + '"'
            + ' onclick="csDeleteUser(this.dataset.delUserId, this.dataset.delEmail)">Delete</button>'
          : '<span class="badge badge-muted" title="you are signed in as this account">you</span>'
      ]);
      USERS_ACCUM = append ? USERS_ACCUM.concat(rows) : rows;
      USERS_PAGE = page;
      USERS_TOTAL = (d && typeof d.count === 'number') ? d.count : USERS_ACCUM.length;
      const more = (USERS_ACCUM.length < USERS_TOTAL && rows.length > 0)
        ? '<div style="text-align:center;margin:12px 0"><button class="btn btn-secondary btn-sm" id="usersMoreBtn" onclick="csUsersMore()">Show more people</button></div>'
        : '';
      el.innerHTML = dataTable(
        ['Name','Email','Role','Plan','Account','Created',''], USERS_ACCUM,
        (USERS_Q ? 'Nobody matches your search' : 'No users yet.')
      ) + more;
      const cnt = document.getElementById('usersCount');
      if (cnt) {
        const shown = USERS_ACCUM.length;
        const range = shown ? ('1–' + shown) : '0';
        cnt.textContent = (USERS_TOTAL === 0)
          ? (USERS_Q ? 'No people match “' + USERS_Q + '”' : 'No people yet')
          : ('Showing ' + range + ' of ' + USERS_TOTAL + (USERS_TOTAL === 1 ? ' person' : ' people')
             + (USERS_Q ? ' matching “' + USERS_Q + '”' : '')
             + ((wantProbe || wantPortfolio) ? ' (filtered)' : ''));
      }
    } catch(e) {
      const info = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Users: ${escapeHtml(e.message)}</p></div></div>`;
      if (append) { try { toast('Could not load more people: ' + e.message, 'error'); } catch (_) {} }
      else { el.innerHTML = info; }
    }
  }
TAB_LOADERS['users'] = async () => { await csLoadUsersTable(1, false); };

// ── Profile → what your plan has used (2026-12-11) ──────────────────────────────────────────────
// GET /api/auth/me/usage is the SAME answer the Android companion reads on its Profile tab, so the
// two surfaces count the same rows. A read that fails paints a sentence, never zeros: "0 contacts"
// would be a claim about the workspace, and an unreachable API cannot make one.
async function loadPlanUsage() {
  const area = document.getElementById('planUsageBody');
  if (!area) return;
  let u;
  try { u = await API.get('/auth/me/usage'); }
  catch (e) {
    area.innerHTML = '<p role="status" style="color:var(--text-secondary);margin:0">Could not read your usage just now. Reload the page to try again.</p>';
    return;
  }
  const num = function (v) { return (typeof v === 'number' && isFinite(v)) ? v.toLocaleString() : '\u2014'; };
  const limit = (typeof u.contacts_limit === 'number' && u.contacts_limit > 0) ? u.contacts_limit : null;
  const pct = limit ? Math.round(((u.contacts || 0) / limit) * 100) : null;
  let h = '<table style="width:100%;border-collapse:collapse"><tbody>';
  const row = function (label, value, hint) {
    h += '<tr><td style="padding:8px;border-bottom:1px solid var(--border)">' + escapeHtml(label) + '</td>' +
      '<td style="padding:8px;border-bottom:1px solid var(--border);text-align:right"><strong>' + value + '</strong>' +
      (hint ? '<div style="font-size:12px;color:var(--text-secondary);font-weight:normal">' + hint + '</div>' : '') +
      '</td></tr>';
  };
  row('Contacts', num(u.contacts) + (limit ? ' <span style="font-weight:normal;color:var(--text-secondary)">of ' + num(limit) + '</span>' : ''),
    limit ? (u.contacts_over_limit
      ? 'Over the contact allowance your plan includes — importing more will be refused until it is raised.'
      : (pct !== null
        ? (pct === 0 && (u.contacts || 0) > 0
          ? 'Less than 1% of the ' + num(limit) + ' contacts your plan includes.'
          : pct + '% of the ' + num(limit) + ' contacts your plan includes.')
        : ''))
      : 'Your plan sets no contact ceiling.');
  row('Pipelines', num(u.pipelines), 'Sales pipelines in this workspace.');
  row('People', num(u.users), 'Team members who can sign in to this workspace.');
  row('Support tickets', num(u.tickets), u.tickets_readable === false ? 'The ticket list could not be read just now.' : 'Tickets on file, open and closed.');
  row('Industries', num(u.industries), 'Industry dashboards configured here.');
  row('API calls today', num(u.api_calls_today), 'Requests made with this workspace’s API keys since midnight.');
  h += '</tbody></table>';
  area.innerHTML = h;
}
