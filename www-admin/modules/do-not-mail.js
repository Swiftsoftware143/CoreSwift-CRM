/* CoreSwift ADMIN console module: do-not-mail
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


// ── DO NOT MAIL (2026-11-23) ───────────────────────────────────────────────────────────────────
// The console screen for the mail-compliance module that had NO UI. Backend (src/mail_compliance/
// mod.rs, mounted at /api/mail-compliance): GET /overview (rates + counts), GET|POST /suppressions,
// DELETE /suppressions/:id, GET /suppressions.csv, GET /addresses.csv. Every call is scoped
// server-side to the caller's own tenant, so nothing here can read another workspace's list.
// Plain words only: what the list is, why a row is on it, and one control per action.
let DNM_STATE = null;

async function loadDoNotMail() {
  const wrap = document.getElementById('dnmWrap');
  if (!wrap) return;                       // the tab was switched away mid-load
  let ov = null, items = [], failed = null;
  try {
    ov = await API.get('/mail-compliance/overview');
    const r = await API.get('/mail-compliance/suppressions');
    items = (r && r.suppressions) || [];
  } catch (e) { failed = e.message; }
  if (!document.getElementById('dnmWrap')) return;
  if (failed) {
    wrap.innerHTML = card('The list could not be loaded',
      '<p style="color:var(--error)">' + escapeHtml(failed) + '</p>' +
      '<p class="form-hint">Nothing was changed. Try again in a moment.</p>',
      '<button class="btn btn-secondary btn-sm" onclick="loadDoNotMail()">Retry</button>');
    return;
  }
  DNM_STATE = { ov: ov || {}, items: items };
  renderDoNotMail();
}

function renderDoNotMail() {
  const wrap = document.getElementById('dnmWrap');
  if (!wrap || !DNM_STATE) return;
  const ov = DNM_STATE.ov || {};
  const items = DNM_STATE.items || [];
  const rates = ov.rates || {};
  const onList = (typeof ov.suppressed === 'number') ? ov.suppressed : items.length;
  const last30 = (typeof ov.suppressed_last_30d === 'number') ? ov.suppressed_last_30d : 0;
  const stat = (n, label, hint) =>
    '<div class="stat-card"><div class="stat-value">' + escapeHtml(String(n)) + '</div>' +
    '<div class="stat-label">' + label + '</div>' +
    (hint ? '<div class="form-hint" style="margin-top:6px">' + hint + '</div>' : '') + '</div>';

  let html = '<div class="stats-grid">' +
    stat(onList, 'addresses on the list', 'None of them is ever emailed again') +
    stat(last30, 'added in the last 30 days', '') +
    stat(rates.bounced || 0, 'hard bounces this month', 'The provider reports these; they land here on their own') +
    stat(rates.complained || 0, 'spam complaints this month', 'A complaint always adds the address') +
    '</div>';

  html += card('Add an address by hand',
    '<div class="form-group"><label for="dnmAddr">Email address</label>' +
    '<input id="dnmAddr" type="email" placeholder="person@example.com" autocomplete="off">' +
    '<p class="form-hint">An address on this list is skipped by everything this workspace sends &mdash; campaign mail, notices and account mail. Lifting one lets future mail through again; it cannot recall anything already sent. A hand-added address is recorded as <strong>manual</strong>, so an operator&#39;s own entry can never be mistaken for the provider&#39;s bounce or a customer&#39;s complaint.</p></div>',
    '<button class="btn btn-primary" onclick="dnmAdd()">Add to the list</button>');

  const rows = items.map(function (it) {
    const when = it.created_at ? new Date(it.created_at).toLocaleString() : '—';
    const why = (it.reason || '') + (it.mail_class && it.mail_class !== 'all' ? ' · ' + it.mail_class : '');
    return [
      '<span style="word-break:break-all">' + escapeHtml(it.address || '') + '</span>',
      escapeHtml(why || '—'),
      escapeHtml(it.source || '—'),
      escapeHtml(when),
      '<button class="btn btn-secondary btn-sm" onclick="dnmRemove(\'' + escapeHtml(String(it.id)) + '\')">Allow again</button>'
    ];
  });
  html += dataTable(['Address', 'Why', 'Added by', 'Added', ''], rows,
    'Nobody has been added yet. An unsubscribe click, a hard bounce or a spam complaint lands an address here on its own.');

  // The do-not-mail list deliberately has NO download: the route answers 410 by design (a file of
  // people who asked not to be mailed is a liability with no operational use). Measured live
  // 2026-12-02: the old button rendered and the click answered "The download failed." — a dead
  // control, so the card states the rule and offers only the download that works.
  html += card('Take a copy',
    '<p class="form-hint">Every contact address in this workspace, one per line, for pasting into an address checker.</p>' +
    '<p class="form-hint">The do-not-mail list itself cannot be downloaded: it is a record of people who asked not to be mailed, so it stays on this screen with each entry shown beside its reason.</p>',
    '<button class="btn btn-secondary btn-sm" onclick="dnmDownload(\'addresses\')">Download all contact addresses (CSV)</button>');

  wrap.innerHTML = html;
}

async function dnmAdd() {
  const addrEl = document.getElementById('dnmAddr');
  const address = ((addrEl && addrEl.value) || '').trim();
  if (!address || address.indexOf('@') < 0) { toast('Type an email address first.', 'warning'); return; }
  try {
    // `reason` must be one of the vocabulary the email_suppressions CHECK accepts
    // (unsubscribed / hard_bounce / complaint / manual / provider): the server answers 400 with the
    // allowed vocabulary for anything else, so free text can never reach the database.
    // A hand-added row is always `manual` — the operator's own entry, never a bounce or a complaint.
    await API.post('/mail-compliance/suppressions', { address: address, reason: 'manual' });
    toast('Added — ' + address + ' will not be emailed again.', 'success');
    await loadDoNotMail();
  } catch (e) {
    toast('Could not add that address: ' + e.message, 'error');
  }
}

async function dnmRemove(id) {
  const items = (DNM_STATE && DNM_STATE.items) || [];
  const row = items.filter(function (it) { return String(it.id) === String(id); })[0];
  const address = (row && row.address) || 'that address';
  if (!confirm('Allow ' + address + ' to receive email again?')) return;
  try {
    await API.del('/mail-compliance/suppressions/' + encodeURIComponent(id));
    toast(address + ' can receive email again.', 'success');
    await loadDoNotMail();
  } catch (e) {
    toast('Could not lift that address: ' + e.message, 'error');
  }
}

async function dnmDownload(kind) {
  const path = kind === 'addresses' ? '/mail-compliance/addresses.csv' : '/mail-compliance/suppressions.csv';
  try {
    const res = await fetch('/api' + path, {
      headers: STATE.token ? { 'Authorization': 'Bearer ' + STATE.token } : {}
    });
    if (!res.ok) throw new Error(res.status === 401 ? 'Your session expired — sign in again.' : 'The download failed.');
    const blob = await res.blob();
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = kind === 'addresses' ? 'addresses.csv' : 'do-not-mail.csv';
    document.body.appendChild(a);
    a.click();
    setTimeout(function () { URL.revokeObjectURL(a.href); a.remove(); }, 1000);
  } catch (e) {
    toast('Could not download the list: ' + e.message, 'error');
  }
}
TAB_RENDERERS['do-not-mail'] = () => {
    return pageHeader('Do not mail',
      'Everyone this workspace must stop emailing — an unsubscribe, a hard bounce, a spam complaint, or a request you took by phone') +
    '<div id="dnmWrap" data-ops="do-not-mail-pane"><div class="loading-wrap"><div class="spinner"></div> Loading the list...</div></div>';
  };

TAB_LOADERS['do-not-mail'] = async () => { await loadDoNotMail(); };
