/* CoreSwift console module: contacts
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// The server's ONE source vocabulary (src/contacts/source.rs -> LABELS; kanban t_7da77ddf). The
// API normalises any other spelling to `Other`, so this is what a person is offered here — never a
// free-text box. The console is a capture door too: without this picker every hand-entered contact
// was `Manual`, and the "who came from Facebook" list could never include one.
const CT_SOURCE_LABELS = ['Facebook', 'Instagram', 'Google', 'LinkedIn', 'TikTok', 'YouTube', 'QR',
  'Web-to-Lead', 'Import', 'Inbound Email', 'Booking', 'Purchase', 'Referral', 'Manual', 'API', 'Other'];


// Placeholder modal stubs
// Contact create — POST /api/contacts (kanban t_fbb30c16). Until then this modal rendered its
// inputs with NO ids and its Save button only called toast('Contact added'), so a contact could
// never be created by hand and `company` could only arrive via a CSV import or a sister-app
// capture.
function showAddContactModal() {
  showModal('Add Contact',
    '<div class="form-group"><label>First name *</label><input type="text" id="ctAddFirst"></div>' +
    '<div class="form-group"><label>Last name *</label><input type="text" id="ctAddLast"></div>' +
    '<div class="form-group"><label>Email</label><input type="email" id="ctAddEmail"></div>' +
    '<div class="form-group"><label>Phone</label><input type="text" id="ctAddPhone"></div>' +
    '<div class="form-group"><label>Company</label><input type="text" id="ctAddCompany"></div>' +
    // City and State are carried by every imported lead and by the directory onboarding flows, so
    // they belong on the form that creates a contact by hand (they were missing entirely).
    '<div class="form-group"><label>City</label><input type="text" id="ctAddCity"></div>' +
    '<div class="form-group"><label>State</label><input type="text" id="ctAddState" placeholder="FL"></div>' +
    // WHERE this person came from (kanban t_7da77ddf). The server stores it as the contact's
    // `source` and applies the matching `Source: <Label>` tag in the same write.
    '<div class="form-group"><label>Source</label><select id="ctAddSource">' +
      CT_SOURCE_LABELS.map(function (l) {
        return '<option value="' + l + '"' + (l === 'Manual' ? ' selected' : '') + '>' + l + '</option>';
      }).join('') +
    '</select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="contact-create" onclick="saveNewContact()">Save</button>');
}

function ctModalValue(id) { const el = document.getElementById(id); return el ? el.value.trim() : ''; }

// POST /api/contacts, then (if the email is already in this account) ASK. Measured 2026-12-07:
// the create door merged by email on every call, so pasting a new name against an address that
// already existed RENAMED that contact (request names win the COALESCE) and the form said
// "Contact created". The server now answers 409 + the existing contact unless the caller opts in
// with ?merge=true; this turns that answer into the two things a person actually means.
let CT_PENDING_MERGE = null;

async function ctPostContact(body, merge) {
  const tok = (typeof STATE !== 'undefined' && STATE.token) || localStorage.getItem('crm_token') || '';
  const headers = { 'Content-Type': 'application/json' };
  if (tok) headers['Authorization'] = 'Bearer ' + tok;
  const res = await fetch('/api/contacts' + (merge ? '?merge=true' : ''), {
    method: 'POST', headers: headers, body: JSON.stringify(body),
  });
  let data = {};
  try { data = await res.json(); } catch (_) {}
  return { status: res.status, data: data };
}

function ctRefreshContacts() {
  if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
}

async function saveNewContact() {
  const first = ctModalValue('ctAddFirst'), last = ctModalValue('ctAddLast');
  if (!first || !last) { toast('First and last name are required', 'error'); return; }
  const body = { first_name: first, last_name: last };
  const email = ctModalValue('ctAddEmail'), phone = ctModalValue('ctAddPhone'), company = ctModalValue('ctAddCompany');
  if (email) body.email = email;
  if (phone) body.phone = phone;
  if (company) body.company = company;
  const city = ctModalValue('ctAddCity'), state = ctModalValue('ctAddState');
  if (city) body.city = city;
  if (state) body.state = state;
  const source = ctModalValue('ctAddSource');
  if (source) body.source = source;
  let out;
  try {
    out = await ctPostContact(body, false);
  } catch (e) {
    toast('Create failed: ' + e.message, 'error'); return;
  }
  if (out.status === 409 && out.data && out.data.existing) {
    const ex = out.data.existing;
    const who = (((ex.first_name || '') + ' ' + (ex.last_name || '')).trim()) || ex.email || 'another contact';
    CT_PENDING_MERGE = body;
    showModal('That email already has a contact',
      '<p style="color:var(--text-secondary);font-size:13px;margin-top:0">' +
        escapeHtml(ex.email || '') + ' belongs to <strong>' + escapeHtml(who) + '</strong> in this account.</p>' +
      '<p style="color:var(--text-secondary);font-size:13px">Open that contact to edit them, or update it with ' +
        'what you typed here (their name becomes ' + escapeHtml(first + ' ' + last) + ').</p>',
      '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
      '<button class="btn btn-secondary" onclick="ctOpenExisting(\'' + ex.id + '\')">Open that contact</button>' +
      '<button class="btn btn-primary" onclick="ctMergeExisting()">Update that contact</button>');
    return;
  }
  if (out.status === 201 || out.status === 200) {
    closeModal();
    toast('Contact created', 'success');
    ctRefreshContacts();
    return;
  }
  toast('Create failed: ' + ((out.data && (out.data.message || (typeof out.data.error === 'string' ? out.data.error : ''))) || ('HTTP ' + out.status)), 'error');
}

function ctOpenExisting(id) {
  closeModal();
  CT_PENDING_MERGE = null;
  if (typeof editContact === 'function') editContact(id);
}

async function ctMergeExisting() {
  if (!CT_PENDING_MERGE) { closeModal(); return; }
  const body = CT_PENDING_MERGE;
  try {
    const out = await ctPostContact(body, true);
    if (out.status !== 200 && out.status !== 201) {
      toast('Could not update that contact: ' + ((out.data && out.data.message) || ('HTTP ' + out.status)), 'error');
      return;
    }
  } catch (e) {
    toast('Could not update that contact: ' + e.message, 'error'); return;
  }
  CT_PENDING_MERGE = null;
  closeModal();
  toast('Existing contact updated', 'success');
  ctRefreshContacts();
}
let CT_EDIT_ID = null;

// Contact editor — GET /api/contacts/{id} then PATCH, so an existing contact (its company
// included) can be corrected by hand. Until t_fbb30c16 this was
// toast('Editing contact: ' + id): the per-row Edit button fetched nothing and saved nothing.
// THE CONTACT CARD (David, 2026-11-25). "First and last name at the top but the person's title might be
// right under it even before phone number and email... contact cards only show cards that's filled... if a
// user opens a contact card and has to add a field specifically there's a button to do it."
//
// So the order is fixed for every user — name, title, phone, email, then the rest — and the CUSTOM fields
// rendered are only the ones that hold a value. A contact with two custom values shows two rows, not
// twenty blanks. The button at the bottom creates a field and re-opens the card with it ready to fill.
async function editContact(id) {
  let c;
  try { c = await API.get('/contacts/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load contact: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Contact not found', 'error'); return; }
  CT_EDIT_ID = id;
  // Filled custom fields only. A failure here must not stop the card opening: the built-in fields are the
  // reason somebody clicked.
  let filled = [];
  try { const d = await API.get('/contacts/' + encodeURIComponent(id) + '/fields'); filled = d.fields || []; }
  catch (e) { filled = []; }
  const customRows = filled.map(function (f) {
    return '<div class="form-group" data-cf="' + escapeHtmlAttr(f.key) + '">' +
      '<label>' + escapeHtml(f.label) + '</label>' +
      '<input type="text" data-cfkey="' + escapeHtmlAttr(f.key) + '" value="' + escapeHtmlAttr(f.value || '') + '">' +
      '</div>';
  }).join('');
  // Purchases ledger (read-only, kanban t_c3f1344f): the same rows the directory purchase webhook
  // writes. A failure here must not stop the card opening — the editable fields are why it opened.
  // Lead score block (lead-scoring spec, 2026-12-28): the score, its band, and — on click — why.
  let scoreHtml = '';
  try {
    const sc = await API.get('/scoring/scores/' + encodeURIComponent(id));
    scoreHtml = ctScoreHtml(sc);
  } catch (e) { scoreHtml = ''; }
  let purchasesHtml = '';
  try {
    const pd = await API.get('/contacts/' + encodeURIComponent(id) + '/purchases');
    purchasesHtml = ctPurchasesHtml(pd);
  } catch (e) {
    purchasesHtml = '<div style="margin-top:16px;border-top:1px solid rgba(128,128,128,.25);padding-top:12px">' +
      '<h4 style="margin:0 0 6px">Purchases</h4>' +
      '<p style="margin:0;color:var(--text-secondary)">Purchases could not be loaded: ' + escapeHtml(e.message || e) + '</p></div>';
  }
  // Call history (kanban t_60fb3c21): every result logged from the Call today screen, newest first —
  // the same rows the contact's timeline endpoint returns.
  let callHistoryHtml = '';
  try { callHistoryHtml = await ctCallHistoryHtml(id); } catch (e) { callHistoryHtml = ''; }
  // MESSAGE CAP ON THE CONTACT (kanban t_3381e438): what this person has been counted for and any
  // 'Held by message cap' note — the same events the timeline endpoint returns, kind "note".
  let msgCapHtml = '';
  try { msgCapHtml = await ctMessageCapHtml(id); } catch (e) { msgCapHtml = ''; }
  // AI NEXT STEP (kanban t_b1f2de71): the box goes FIRST on the record — one suggestion, the reason
  // it makes, and a drafted message. Opening the card asks the server for it (the server hands back
  // the saved one while the contact has no new activity). A failure here must not stop the card
  // opening: the editable fields are the reason somebody clicked.
  let nextStepHtml = '';
  try { nextStepHtml = await nsLoadForContact(id); }
  catch (e) { nextStepHtml = nsBoxError(e); }
  showModal('Contact',
    // The ledger goes FIRST on the card (kanban t_c3f1344f): opening a contact should show what they
    // have bought, whether a subscription is active and how long they have been a customer before
    // the editable fields below — a block at the very bottom of a long form is hidden until scrolled.
    nextStepHtml + scoreHtml + purchasesHtml + msgCapHtml + callHistoryHtml +
    '<div style="margin:14px 0 4px;border-top:1px solid rgba(128,128,128,.25)"></div>' +
    '<div class="form-group"><label>First name *</label><input type="text" id="ctEditFirst" value="' + escapeHtmlAttr(c.first_name || '') + '"></div>' +
    '<div class="form-group"><label>Last name *</label><input type="text" id="ctEditLast" value="' + escapeHtmlAttr(c.last_name || '') + '"></div>' +
    // Title sits directly under the name, before phone and email.
    '<div class="form-group"><label>Title</label><input type="text" id="ctEditTitle" value="' + escapeHtmlAttr(c.title || '') + '"></div>' +
    '<div class="form-group"><label>Phone</label><input type="text" id="ctEditPhone" value="' + escapeHtmlAttr(c.phone || '') + '"></div>' +
    '<div class="form-group"><label>Email</label><input type="email" id="ctEditEmail" value="' + escapeHtmlAttr(c.email || '') + '"></div>' +
    '<div class="form-group"><label>Company</label><input type="text" id="ctEditCompany" value="' + escapeHtmlAttr(c.company || '') + '"></div>' +
    // The source is FIRST-TOUCH (source.rs): it records who found the person and a later edit does
    // not rewrite it, so the card shows it and offers no way to change it. The stored column is the
    // canonical tag name ("Source: Facebook"), so the page-facing label prints the tail only.
    (c.source ? '<div class="form-group"><label>Came from</label><div style="font-size:13px;color:var(--text-secondary)">' + escapeHtml(String(c.source).replace(/^Source:\s*/i, '')) + ' <span style="opacity:.7">\u00b7 recorded when the contact was captured</span></div></div>' : '') +
    '<div class="form-group"><label>City</label><input type="text" id="ctEditCity" value="' + escapeHtmlAttr(c.city || '') + '"></div>' +
    '<div class="form-group"><label>State</label><input type="text" id="ctEditState" value="' + escapeHtmlAttr(c.state || '') + '"></div>' +
    (customRows ? '<hr style="margin:12px 0;border:0;border-top:1px solid rgba(128,128,128,.25)">' + customRows : '') +
    '<div class="form-group" style="margin-top:10px">' +
      '<label style="font-weight:400;color:var(--text-secondary)">Add a field to this contact</label>' +
      '<div style="display:flex;gap:8px">' +
        '<input type="text" id="ctNewFieldLabel" placeholder="Field name, e.g. Sponsor tier" style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" onclick="addContactField()">Add a field</button>' +
      '</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-danger btn-sm" data-ops="contact-delete-from-editor" onclick="deleteContactFromEditor()">Delete</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="contact-update" onclick="saveContactEdit()">Save</button>');
}


// ── LEAD SCORE ON THE CONTACT CARD (lead-scoring spec, 2026-12-28) ────────────────────────
// Score 0-100 = fit (max 30) + engagement (max 70). Bands: Hot 70+, Warm 40-69, Cool 15-39,
// Cold under 15. Clicking the score lists why ("Replied to email, +20").
function ctScoreHtml(s) {
  if (!s || s.total_score === undefined) return '';
  const band = String(s.category || 'cold');
  const colours = { hot: '#ef4444', warm: '#f59e0b', cool: '#3b82f6', cold: '#6b7280' };
  const names = { hot: 'Hot', warm: 'Warm', cool: 'Cool', cold: 'Cold' };
  const rs = s.reasons || [];
  const why = rs.length
    ? rs.slice(0, 15).map(function (x) {
        return '<div style="font-size:.85rem;color:var(--text-secondary)">' + escapeHtml(x.reason || x.event_type) + '</div>';
      }).join('')
    : '<div style="font-size:.85rem;color:var(--text-secondary)">Nothing scored yet — a link click, campaign completion, reply, booking or quote request adds points.</div>';
  const fitLine = '<div style="font-size:.85rem;color:var(--text-secondary)">Fit ' + (s.fit_score || 0) + '/30' +
    (s.fit && s.fit.reason ? ' \u00b7 ' + escapeHtml(s.fit.reason) : '') +
    ' \u00b7 Engagement ' + (s.engagement_score || 0) + '/70</div>';
  const ready = s.ready_now ? ' <span style="opacity:.85">\u00b7 READY NOW</span>' : '';
  return '<div style="margin:0 0 10px">' +
    '<div role="button" tabindex="0" title="Click to see why this contact has this score" ' +
      'onclick="var w=document.getElementById(\'ctScoreWhy\');if(w){w.style.display=(w.style.display===\'none\'?\'block\':\'none\');}" ' +
      'style="display:inline-flex;align-items:center;gap:8px;cursor:pointer;padding:6px 12px;border-radius:999px;' +
      'border:1px solid ' + (colours[band] || '#6b7280') + '">' +
      '<strong style="font-size:1.05rem">' + (s.total_score || 0) + '</strong>' +
      '<span style="color:' + (colours[band] || '#6b7280') + ';font-weight:600">' + escapeHtml(names[band] || band) + '</span>' +
      ready + '<span style="font-size:.75rem;color:var(--text-secondary)">click for why</span>' +
    '</div>' +
    '<div id="ctScoreWhy" style="display:none;margin-top:6px;padding:8px 10px;border-radius:8px;background:var(--bg-secondary)">' +
      fitLine + why +
    '</div></div>';
}

// ── PURCHASES BLOCK on the contact card (kanban t_c3f1344f) ──────────────────────────────
// Read-only: the same ledger rows the directory purchase webhook and this console's Products tab
// write. The card renders lifetime / tenure / active months and the active subscription (when one is
// still within its period), then the rows newest-first. No new inputs — the ledger is edited on the
// Products tab.

function ctTenurePhrase(months) {
  const m = Number(months) || 0;
  if (m <= 0) return 'Customer for less than a month';
  return 'Customer for ' + m + ' month' + (m === 1 ? '' : 's');
}

function ctIntervalLabel(iv) {
  return { one_off: 'Once', monthly: 'Monthly', quarterly: 'Quarterly', yearly: 'Yearly' }[iv] || (iv || '—');
}

// directory/integration rows carry the seller's app name (source_app); the other writers use a fixed
// word. "subscription" is covered here for completeness — today a plan purchase arrives as an
// integration row whose source_app is the app that billed it.
function ctPurchaseSource(r) {
  const src = String(r.source || '').toLowerCase();
  if (src === 'directory' || src === 'integration') return r.source_app || (src === 'directory' ? 'Directory' : 'Integration');
  return { manual: 'Manual', booking: 'Booking', deal: 'Deal', subscription: 'Subscription' }[src] || (r.source || '—');
}

function ctPurchasesHtml(d) {
  const s = (d && d.summary) || {};
  const rows = (d && Array.isArray(d.purchases)) ? d.purchases : [];
  const subs = (s && Array.isArray(s.subscriptions)) ? s.subscriptions : [];
  const count = Number(s.purchases_count) || 0;
  const lifetime = bkMoney(s.lifetime_cents);
  const active = Number(s.months_active) || 0;
  let headline;
  if (count === 0 && !subs.length) {
    headline = '<strong>Lifetime: ' + lifetime + '</strong> &middot; No purchases yet';
  } else {
    headline = '<strong>Lifetime: ' + lifetime + '</strong> &middot; ' + count + ' purchase' + (count === 1 ? '' : 's') +
      ' &middot; ' + ctTenurePhrase(s.tenure_months) + ' &middot; active ' + active + ' month' + (active === 1 ? '' : 's');
    if (Number(s.cancelled_cents) > 0) {
      headline += ' &middot; cancelled ' + bkMoney(s.cancelled_cents);
    }
  }
  let h = '<div style="margin-top:16px;border-top:1px solid rgba(128,128,128,.25);padding-top:12px">' +
    '<h4 style="margin:0 0 8px">Purchases</h4>' +
    '<p style="margin:0 0 8px;color:var(--text-secondary)">' + headline + '</p>';
  // ── SUBSCRIPTIONS + TENURE (kanban t_64f09d1f) ─────────────────────────────────────────────
  // One line per subscription on record: "Premium · 6 months" while active, and
  // "Premium · 6 months, ended 2027-03-15" once it has ended — the history stays on the card.
  if (subs.length) {
    h += '<div id="ctSubscriptions" style="margin:0 0 10px">';
    subs.forEach(function (sub) {
      const isActive = String(sub.status) === 'active';
      h += '<div style="margin:0 0 4px" data-subscription="' + escapeHtmlAttr(String(sub.id || '')) + '" data-sub-status="' + escapeHtmlAttr(String(sub.status || '')) + '">' +
        '<strong>' + escapeHtml(sub.tenure || '') + '</strong>' +
        ' &mdash; ' + escapeHtml(isActive ? 'Active' : 'Cancelled') +
        (isActive
          ? ', started ' + (sub.started_at ? new Date(sub.started_at).toLocaleDateString() : '—') +
            ', renews ' + (sub.current_period_end ? new Date(sub.current_period_end).toLocaleDateString() : '—')
          : (sub.ended_at ? ', ended ' + new Date(sub.ended_at).toLocaleDateString() : '')) +
        ' &middot; ' + bkMoney(sub.amount_cents) + ' ' + escapeHtml(ctIntervalLabel(sub.interval)) +
        ' &middot; ' + Number(sub.cycles || 0) + ' cycle' + (Number(sub.cycles) === 1 ? '' : 's') +
        '</div>';
    });
    h += '</div>';
  }
  const asub = s.active_subscription;
  if (asub) {
    h += '<p style="margin:0 0 8px"><strong>Active:</strong> ' + escapeHtml(asub.product_name) +
      ' &mdash; ' + bkMoney(asub.amount_cents) + ' ' + escapeHtml(ctIntervalLabel(asub.interval)) +
      ' &mdash; started ' + (asub.started_at ? new Date(asub.started_at).toLocaleDateString() : '—') +
      ', renews ' + (asub.renews_on ? new Date(asub.renews_on).toLocaleDateString() : '—') + '</p>';
  }
  if (rows.length) {
    h += '<div class="table-wrap"><table class="table"><thead><tr>' +
      '<th>Product</th><th>Amount</th><th>Type</th><th>Covers</th><th>Paid</th><th>Status</th><th>Source</th>' +
      '</tr></thead><tbody>' +
      rows.map(function (r) {
        return '<tr><td>' + escapeHtml(r.product_name || '—') + '</td>' +
          '<td>' + bkMoney(r.amount_cents) + '</td>' +
          '<td>' + escapeHtml(ctIntervalLabel(r.interval)) + '</td>' +
          '<td>' + (r.period_start ? new Date(r.period_start).toLocaleDateString() +
            (r.period_end ? ' &rarr; ' + new Date(r.period_end).toLocaleDateString() : '') : '—') + '</td>' +
          '<td>' + (r.paid_at ? new Date(r.paid_at).toLocaleDateString() : '—') + '</td>' +
          '<td>' + escapeHtml(r.status || '—') + '</td>' +
          '<td>' + escapeHtml(ctPurchaseSource(r)) + '</td></tr>';
      }).join('') + '</tbody></table></div>';
  } else {
    h += '<p style="margin:0;color:var(--text-secondary)">No purchases recorded for this contact yet.</p>';
  }
  h += '</div>';
  return h;
}

// Create a field on the fly from the card, then re-open the card so it can be filled immediately. The field
// is a real account field from this moment: it appears on every contact's card that carries a value.
async function addContactField() {
  const label = (ctModalValue('ctNewFieldLabel') || '').trim();
  if (!label) { toast('Name the field first', 'error'); return; }
  try {
    await API.post('/contacts/custom-fields', { label: label, field_type: 'text' });
    toast('Field added — fill it in', 'success');
    editContact(CT_EDIT_ID);
  } catch (e) { toast('Could not add the field: ' + e.message, 'error'); }
}

// ── CONTACT FIELDS (2026-12-02) ──────────────────────────────────────────────────────
// GET/POST /api/contacts/custom-fields had callers (the card's field list and "Add a field"),
// but PATCH/DELETE /api/contacts/custom-fields/:id had none: a field could be created from a
// contact card and then never renamed or retired, and the deal side of the same feature has had
// both since 2026-11-21. This is the same manager, on the page whose records carry the fields.
var CTF = { rows: [] };

async function ctLoadFields() {
  const el = document.getElementById('ctFieldsWrap');
  if (!el) return;
  let rows = [];
  try {
    const d = await API.get('/contacts/custom-fields');
    rows = (d && Array.isArray(d.fields)) ? d.fields : [];
  } catch (e) {
    el.innerHTML = card('Contact fields', '<p style="color:var(--text-secondary)">Could not read your contact fields: ' + escapeHtml(e.message || String(e)) + '</p>');
    return;
  }
  CTF.rows = rows;
  const active = rows.filter(function (f) { return f.is_active !== false; });
  const body = '<p style="color:var(--text-secondary);margin:0 0 10px">The extra details this account records on a contact. Retiring a field stops it appearing; the values already recorded are kept.</p>' +
    (active.length
      ? dataTable(['Name', 'Key', 'Type', ''], active.map(function (f) {
          return [
            '<strong>' + escapeHtml(f.label) + '</strong>',
            '<code>' + escapeHtml(f.key) + '</code>',
            escapeHtml(f.field_type || 'text'),
            '<button type="button" class="btn btn-ghost btn-xs" data-ctf-rename="' + escapeHtmlAttr(String(f.id)) + '" data-ctf-label="' + escapeHtmlAttr(f.label) + '">Rename</button>' +
            '<button type="button" class="btn btn-ghost btn-xs" data-ctf-retire="' + escapeHtmlAttr(String(f.id)) + '" data-ctf-label="' + escapeHtmlAttr(f.label) + '">Retire</button>'
          ];
        }), '')
      : '<p style="color:var(--text-secondary);font-size:13px">No contact fields yet. Add one from any contact card ("Add a field to this contact").</p>');
  el.innerHTML = card('Contact fields', body);
}

function ctFieldRename(id, label) {
  showModal('Rename this contact field',
    '<div class="form-group"><label>Name</label><input type="text" id="ctfLabel" value="' + escapeHtmlAttr(label) + '" autofocus></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">The key used by imports and agents does not change.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="ctfSave">Save</button>');
  document.getElementById('ctfSave').onclick = async function () {
    const v = (document.getElementById('ctfLabel').value || '').trim();
    if (!v) { toast('Give the field a name', 'error'); return; }
    try {
      await API.patch('/contacts/custom-fields/' + encodeURIComponent(id), { label: v });
      closeModal(); toast('Field renamed', 'success'); ctLoadFields();
    } catch (e) { toast('Could not rename it: ' + (e.message || e), 'error'); }
  };
}

async function ctFieldRetire(id, label) {
  if (!confirmThen('Retire the contact field "' + label + '"? It stops appearing on cards and in the editor; values already recorded are kept.')) return;
  try { await API.del('/contacts/custom-fields/' + encodeURIComponent(id)); toast('Field retired', 'success'); ctLoadFields(); }
  catch (e) { toast('Could not retire it: ' + (e.message || e), 'error'); }
}

document.addEventListener('click', function (ev) {
  const t = ev.target; if (!t || !t.closest) return;
  const ren = t.closest('[data-ctf-rename]');
  if (ren) { ev.preventDefault(); ctFieldRename(ren.getAttribute('data-ctf-rename'), ren.getAttribute('data-ctf-label')); return; }
  const ret = t.closest('[data-ctf-retire]');
  if (ret) { ev.preventDefault(); ctFieldRetire(ret.getAttribute('data-ctf-retire'), ret.getAttribute('data-ctf-label')); return; }
});

async function saveContactEdit() {
  const id = CT_EDIT_ID;
  if (!id) { toast('No contact selected', 'error'); return; }
  const first = ctModalValue('ctEditFirst'), last = ctModalValue('ctEditLast');
  if (!first || !last) { toast('First and last name are required', 'error'); return; }
  try {
    await API.patch('/contacts/' + encodeURIComponent(id), {
      first_name: first, last_name: last,
      email: ctModalValue('ctEditEmail'), phone: ctModalValue('ctEditPhone'),
      title: ctModalValue('ctEditTitle'),
      company: ctModalValue('ctEditCompany'),
      city: ctModalValue('ctEditCity'), state: ctModalValue('ctEditState'),
    });
    // The custom fields on the card go to their own endpoint. Only the ones RENDERED are sent, which are the
    // ones already filled — plus anything just typed. An empty box clears that field, which is how a value
    // comes off a card without opening a manager.
    const cfInputs = document.querySelectorAll('[data-cfkey]');
    if (cfInputs.length) {
      const values = {};
      cfInputs.forEach(function (inp) { values[inp.getAttribute('data-cfkey')] = inp.value; });
      try { await API.put('/contacts/' + encodeURIComponent(id) + '/fields', { values: values }); }
      catch (e) { toast('Saved the contact, but a field was refused: ' + e.message, 'error'); }
    }
    closeModal();
    toast('Contact updated', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
  } catch (e) {
    toast('Update failed: ' + e.message, 'error');
  }
}
// Delete a contact — DELETE /api/contacts/{id}, tenant-scoped and permanent. The console had no
// caller for the endpoint, so a duplicate or a leftover test row could not be removed from the
// product while the Duplicates screen tells the operator to "delete the others on the Contacts
// screen". Same code as the served tree (/opt/swift/nginx/www-app/coreswift).
function deleteContact(id) {
  confirmThen('Delete this contact? This removes the record for good.', function () {
    API.del('/contacts/' + encodeURIComponent(id))
      .then(function () {
        toast('Contact deleted', 'success');
        if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
      })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

function deleteContactFromEditor() {
  const id = CT_EDIT_ID;
  if (!id) { toast('No contact selected', 'error'); return; }
  confirmThen('Delete this contact? This removes the record for good.', function () {
    API.del('/contacts/' + encodeURIComponent(id))
      .then(function () {
        closeModal();
        CT_EDIT_ID = null;
        toast('Contact deleted', 'success');
        if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
      })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

// Company create + editor — POST /api/companies and GET/PATCH /api/companies/{id} (kanban
// t_f582ff76). Both controls were toast-only: "+ Add Company" rendered three id-less inputs and
// its Save was closeModal();toast('Company added') — no request, no row — and the per-row Edit
// button was toast('Editing company: ' + id). A tenant could therefore neither create nor
// correct a company from this tab, although the API has always supported both.
const CO_FORM_FIELDS = [
  { key: 'name',          label: 'Company name *', id: 'Name',     type: 'text' },
  { key: 'domain',        label: 'Domain',         id: 'Domain',   type: 'text' },
  { key: 'industry',      label: 'Industry',       id: 'Industry', type: 'text' },
  { key: 'size',          label: 'Size',           id: 'Size',     type: 'text' },
  { key: 'phone',         label: 'Phone',          id: 'Phone',    type: 'text' },
  { key: 'email',         label: 'Email',          id: 'Email',    type: 'email' },
  { key: 'website',       label: 'Website',        id: 'Website',  type: 'url' },
  { key: 'address_line1', label: 'Address line 1', id: 'Addr1',    type: 'text' },
  { key: 'address_line2', label: 'Address line 2', id: 'Addr2',    type: 'text' },
  { key: 'city',          label: 'City',           id: 'City',     type: 'text' },
  { key: 'state',         label: 'State',          id: 'State',    type: 'text' },
  { key: 'postal_code',   label: 'Postal code',    id: 'Postal',   type: 'text' },
  { key: 'country',       label: 'Country',        id: 'Country',  type: 'text' },
  { key: 'description',   label: 'Description',    id: 'Description', type: 'textarea' },
  { key: 'notes',         label: 'Notes',          id: 'Notes',    type: 'textarea' },
];

function coModalValue(id) { const el = document.getElementById(id); return el ? el.value.trim() : ''; }

function coFieldHtml(prefix, f, val) {
  const v = (val === null || val === undefined) ? '' : String(val);
  const control = f.type === 'textarea'
    ? '<textarea rows="3" id="' + prefix + f.id + '">' + escapeHtml(v) + '</textarea>'
    : '<input type="' + f.type + '" id="' + prefix + f.id + '" value="' + escapeHtmlAttr(v) + '">';
  return '<div class="form-group"><label>' + f.label + '</label>' + control + '</div>';
}

function showAddCompanyModal() {
  showModal('Add Company',
    CO_FORM_FIELDS.map(f => coFieldHtml('coAdd', f, '')).join(''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="company-create" onclick="saveNewCompany()">Save</button>');
}

async function saveNewCompany() {
  const name = coModalValue('coAddName');
  if (!name) { toast('Company name is required', 'error'); return; }
  // POST /api/companies takes every profile column as OPTIONAL (CreateCompanyRequest; only `name`
  // is required), so blanks are omitted instead of stored as empty strings.
  const body = { name: name };
  CO_FORM_FIELDS.forEach(f => {
    if (f.key === 'name') return;
    const v = coModalValue('coAdd' + f.id);
    if (v) body[f.key] = v;
  });
  try {
    await API.post('/companies', body);
    closeModal();
    toast('Company created', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['companies']) TAB_LOADERS['companies']();
  } catch (e) {
    toast('Create failed: ' + e.message, 'error');
  }
}

let CO_EDIT = null;   // { id, orig } — the row the editor was opened on

// Company editor — GET /api/companies/{id} prefills it, PATCH /api/companies/{id} saves it.
// Until t_f582ff76 this was toast('Editing company: ' + id), so the row was unreadable and
// uneditable from the tab.
async function editCompany(id) {
  let c;
  try { c = await API.get('/companies/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load company: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Company not found', 'error'); return; }
  CO_EDIT = { id: id, orig: c };
  showModal('Edit Company',
    CO_FORM_FIELDS.map(f => coFieldHtml('coEdit', f, c[f.key])).join(''),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="company-update" onclick="saveCompanyEdit()">Save</button>');
}

// ── Delete a company (2026-12-10) ────────────────────────────────────────────────────────────────
// `DELETE /api/companies/:id` has existed since the companies module shipped (src/companies/mod.rs,
// handler `delete`: hard delete + a `company.deleted` audit row), but NO screen ever called it — the
// Companies table offered View and Edit only, so a junk or duplicated organisation could never leave
// the list. This is the control that reaches the route the server already had; the sentence names the
// company so the confirmation cannot be mistaken for a different row, and the list is repainted from
// the server afterwards rather than patched locally.
function deleteCompany(btn) {
  const id = btn && btn.getAttribute ? btn.getAttribute('data-del-company') : '';
  const name = btn && btn.getAttribute ? (btn.getAttribute('data-del-name') || 'this company') : 'this company';
  if (!id) return;
  confirmThen('Delete ' + name + ' for ever? Its record goes with it; the contacts and deals that point at it stay in your pipeline, unlinked.', async function () {
    try {
      await API.del('/companies/' + encodeURIComponent(id));
      closeModal();
      toast(name + ' deleted', 'success');
      if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['companies']) TAB_LOADERS['companies']();
    } catch (e) {
      toast('Could not delete ' + name + ': ' + ((e && e.message) ? e.message : e), 'error');
    }
  });
}

async function saveCompanyEdit() {
  const cur = CO_EDIT;
  if (!cur || !cur.id) { toast('No company selected', 'error'); return; }
  const name = coModalValue('coEditName');
  if (!name) { toast('Company name is required', 'error'); return; }
  // Only CHANGED fields are sent: PATCH binds every column as COALESCE($n, column)
  // (src/companies/handlers.rs::update), so NULL means "leave it alone" and an empty string is the
  // one value that CLEARS a text column. That is survivable here because `companies.domain` is
  // indexed but NOT unique — the contact editor's blank-email 500 (idx_contacts_tenant_email) has
  // no counterpart on this table (measured: \d companies).
  const body = {};
  CO_FORM_FIELDS.forEach(f => {
    const v = coModalValue('coEdit' + f.id);
    const raw = cur.orig[f.key];
    const was = (raw === null || raw === undefined) ? '' : String(raw);
    if (v !== was) body[f.key] = v;
  });
  if (!Object.keys(body).length) { closeModal(); toast('No changes to save', 'info'); return; }
  try {
    await API.patch('/companies/' + encodeURIComponent(cur.id), body);
    closeModal();
    toast('Company updated', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['companies']) TAB_LOADERS['companies']();
  } catch (e) {
    toast('Update failed: ' + e.message, 'error');
  }
}


// ========== CONTACTS: SERVER PAGING + SERVER SEARCH (2026-12-01) ==========
// GET /api/contacts and /api/contacts/search both answer {contacts, page, per_page, total}.
// This state is what makes page 2..N reachable: before it, the tab rendered the first 50 rows
// and the search box filtered only those rows (so contact 51 was invisible and unfindable).
const CT_STATE = { page: 1, per_page: 50, q: '', total: 0, seq: 0 };
let CT_SEARCH_TIMER = null;

function ctPagerHtml(total, page, perPage) {
  const pages = Math.max(1, Math.ceil(total / perPage));
  const from = total === 0 ? 0 : (page - 1) * perPage + 1;
  const to = Math.min(page * perPage, total);
  const label = 'Showing ' + from + '\u2013' + to + ' of ' + total + ' contact' + (total === 1 ? '' : 's') +
    (CT_STATE.q ? ' matching \u201c' + escapeHtml(CT_STATE.q) + '\u201d' : '');
  let controls = '';
  if (pages > 1) {
    controls = '<span style="display:flex;gap:8px;align-items:center">' +
      '<button class="btn btn-ghost btn-sm" type="button"' + (page <= 1 ? ' disabled' : '') + ' onclick="ctGo(' + (page - 1) + ')">\u2190 Previous</button>' +
      '<span style="font-size:13px;color:var(--text-secondary)">Page ' + page + ' of ' + pages + '</span>' +
      '<button class="btn btn-ghost btn-sm" type="button"' + (page >= pages ? ' disabled' : '') + ' onclick="ctGo(' + (page + 1) + ')">Next \u2192</button>' +
      '</span>';
  }
  return '<div class="card" style="margin-top:12px"><div class="card-body" style="display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap">' +
    '<span style="color:var(--text-secondary);font-size:13px">' + label + '</span>' + controls + '</div></div>';
}

async function ctLoadContacts() {
  const el = document.getElementById('contactsTable');
  const pager = document.getElementById('contactsPager');
  if (!el) return;
  const seq = ++CT_STATE.seq;
  const q = CT_STATE.q;
  const paging = 'page=' + CT_STATE.page + '&per_page=' + CT_STATE.per_page;
  try {
    const data = q
      ? await API.get('/contacts/search?q=' + encodeURIComponent(q) + '&' + paging)
      : await API.get('/contacts?' + paging);
    if (seq !== CT_STATE.seq) return; // a newer keystroke or page already asked
    const contacts = famList(data, 'contacts');
    const list = Array.isArray(contacts) ? contacts : [];
    CT_STATE.total = Number((data && data.total) || list.length) || 0;
    const rows = list.map(c => [
      escapeHtml(c.name || c.full_name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || '\u2014'),
      escapeHtml(c.email || '\u2014'),
      escapeHtml(c.phone || '\u2014'),
      escapeHtml(c.company || c.company_name || '\u2014'),
      escapeHtml(c.city || '\u2014'),
      `<button class="btn btn-ghost btn-xs" onclick="editContact('${c.id}')">Edit</button> <button class="btn btn-ghost btn-xs" onclick="ctOpenTags('${c.id}')">Tags</button> <button class="btn btn-ghost btn-xs" data-ops="contact-delete" onclick="deleteContact('${c.id}')">Delete</button>`
    ]);
    el.innerHTML = dataTable(
      ['Name','Email','Phone','Company','City','Actions'], rows,
      q ? 'No contacts match \u201c' + escapeHtml(q) + '\u201d.' : 'No contacts yet. Add your first contact to get started.'
    );
    if (pager) pager.innerHTML = ctPagerHtml(CT_STATE.total, CT_STATE.page, CT_STATE.per_page);
  } catch (e) {
    if (seq !== CT_STATE.seq) return;
    el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('your contacts'))}</p></div></div>`;
    if (pager) pager.innerHTML = '';
  }
}

function ctGo(page) {
  if (!page || page < 1) return;
  CT_STATE.page = page;
  ctLoadContacts();
}

function ctSearch(value) {
  clearTimeout(CT_SEARCH_TIMER);
  CT_SEARCH_TIMER = setTimeout(() => {
    const q = (value || '').trim();
    if (q === CT_STATE.q) return;
    CT_STATE.q = q;
    CT_STATE.page = 1;
    ctLoadContacts();
  }, 300);
}

// Contact/company filters
function filterContacts(query) {
  // Simple client-side filter on table text
  const table = document.querySelector('#contactsTable table');
  if (!table) return;
  const rows = table.querySelectorAll('tbody tr');
  const q = query.toLowerCase();
  rows.forEach(row => {
    row.style.display = row.textContent.toLowerCase().includes(q) ? '' : 'none';
  });
}
function filterCompanies(query) {
  const table = document.querySelector('#companiesTable table');
  if (!table) return;
  const rows = table.querySelectorAll('tbody tr');
  const q = query.toLowerCase();
  rows.forEach(row => {
    row.style.display = row.textContent.toLowerCase().includes(q) ? '' : 'none';
  });
}
// Which tag's "what hangs off it" panel is open, and the tags this screen last read (so the
// panel can name a tag without putting its name into an inline onclick string).
let TG_USAGE = null;
let TG_TAGS = {};
async function loadTagsTab() {
  const el = document.getElementById('tagsTable');
  if (!el) return;
  try {
    // These are the /api/v1 routes (kanban t_21b29b36): the SAME handlers the console served on
    // /api/tags, mounted where an issued key is also a credential. A screen calling a route the API
    // does not expose is a capability nobody outside a browser can reach, which is exactly the gap
    // David reported — so the UI and the API now name one path.
    const cats = famList(await API.get('/v1/tags/categories'), 'categories');
    const tags = famList(await API.get('/v1/tags'), 'tags');
    let h = card('Categories (' + cats.length + ')',
      dataTable(['Name', 'Colour', 'Created', 'Actions'],
        cats.map(function (c) {
          return [
            fh(c.name),
            '<span class="badge" style="background:' + (c.color || 'var(--accent-subtle)') + ';color:#fff">' + fh(c.color) + '</span>',
            c.created_at ? new Date(c.created_at).toLocaleDateString() : '—',
            '<button class="btn btn-ghost btn-xs" onclick="tgToggleExclusive(\'' + c.id + '\',' + (c.is_exclusive ? 'false' : 'true') + ')">'
            + (c.is_exclusive ? 'Allow several' : 'Only one at a time') + '</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="tgDeleteCategory(\'' + c.id + '\')">Delete</button>'
          ];
        }), 'No categories yet — create one to group your tags.'), '');
    h += '<br>' + card('Tags (' + tags.length + ')',
      '<p style="color:var(--text-secondary);margin:0 0 10px;font-size:13px">Press a tag to see everything that starts when it is applied: the automation rules that listen for it and the email sequences it triggers, with what is live and when the next message is due.</p>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
        (tags.length ? tags.map(function (t) {
          TG_TAGS[t.id] = t;
          const cat = cats.find(function (c) { return c.id === t.category_id; });
          return '<span class="badge" role="button" tabindex="0" title="What starts when this tag is applied" style="cursor:pointer;background:' + (t.color || '#6366f1') + ';color:' + csBadgeInk(t.color) + ';padding:6px 12px" onclick="tgShowUsage(\'' + t.id + '\')">' +
            escapeHtml(t.name) + (cat ? ' · ' + escapeHtml(cat.name) : '') +
            ' <a href="#" style="color:inherit" onclick="event.stopPropagation();tgRenameTag(\'' + t.id + '\');return false" title="Rename tag">✎</a>' +
            ' <a href="#" style="color:inherit" onclick="event.stopPropagation();tgAssignTag(\'' + t.id + '\');return false" title="Assign to a contact">＋</a>' +
            ' <a href="#" style="color:inherit" onclick="event.stopPropagation();tgDeleteTag(\'' + t.id + '\');return false" title="Delete tag">✕</a></span>';
        }).join('') : '<span class="config-desc">No tags yet.</span>') + '</div>' +
      '<div id="tagUsagePanel"></div>', '');
    el.innerHTML = h;
    // A refresh (after a delete, an assign, or pressing the tab again) keeps the open panel.
    if (TG_USAGE) tgShowUsage(TG_USAGE);
  } catch (e) { famErr(el, 'Tags', e); }
}
/// One tag's answer to "what happens when this tag lands?" (kanban t_5d521221): the rules the
/// automation engine would actually fire for it, and the sequences whose trigger names it.
function tgUsageHtml(d) {
  const name = (d.tag && d.tag.name) || 'this tag';
  const rules = Array.isArray(d.rules) ? d.rules : [];
  const seqs = Array.isArray(d.sequences) ? d.sequences : [];
  let h = '<div style="margin-top:14px;border-top:1px solid var(--border);padding-top:12px">' +
    '<div class="config-label" style="font-size:14px">When &ldquo;' + escapeHtml(name) + '&rdquo; is applied</div>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin:4px 0 10px">The tag is written first, then everything below starts. A rule can add a second tag, and that tag&rsquo;s own rules then run &mdash; that is how chains are built.</p>' +
    '<h4 style="margin:8px 0 6px">Automation rules (' + rules.length + ')</h4>';
  h += rules.length
    ? dataTable(['Rule', 'When', 'Then', 'State', 'Times run', 'Last run'], rules.map(function (r) {
        const active = r.is_active !== false;
        return [
          '<strong>' + escapeHtml(r.name || '—') + '</strong>',
          escapeHtml(String(r.trigger_type || '—')),
          escapeHtml(String(r.action_type || '—')),
          active ? '<span class="badge badge-success">Active</span>' : '<span class="badge badge-muted">Not active</span>',
          String(r.execution_count || 0),
          r.last_executed_at ? new Date(r.last_executed_at).toLocaleString() : 'never'
        ];
      }), '')
    : '<p style="color:var(--text-secondary);font-size:13px;margin:0 0 10px">No automation rule listens for this tag.</p>';
  h += '<h4 style="margin:14px 0 6px">Email sequences (' + seqs.length + ')</h4>';
  h += seqs.length
    ? dataTable(['Sequence', 'State', 'People mid-sequence', 'Next message'], seqs.map(function (s) {
        return [
          '<strong>' + escapeHtml(s.name || '—') + '</strong>',
          s.is_active ? '<span class="badge badge-success">Active</span>' : '<span class="badge badge-muted">' + escapeHtml(String(s.status || 'draft')) + '</span>',
          String(s.active_enrolments || 0),
          s.next_send_at ? new Date(s.next_send_at).toLocaleString() : 'nothing due'
        ];
      }), '')
    : '<p style="color:var(--text-secondary);font-size:13px;margin:0">No email sequence starts from this tag.</p>';
  if (!rules.length && !seqs.length) {
    h += '<p style="color:var(--text-secondary);font-size:13px;margin:10px 0 0">Applying this tag only labels the contact &mdash; nothing else runs.</p>';
  }
  return h + '</div>';
}
async function tgShowUsage(id) {
  const el = document.getElementById('tagUsagePanel');
  if (!el) return;
  const t = TG_TAGS[id] || {};
  TG_USAGE = id;
  el.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Reading what &ldquo;' + escapeHtml(t.name || 'this tag') + '&rdquo; starts...</div>';
  try {
    el.innerHTML = tgUsageHtml(await API.get('/v1/tags/' + encodeURIComponent(id) + '/attached'));
  } catch (e) {
    TG_USAGE = null;
    el.innerHTML = icErr('Could not read what this tag starts', e.message);
  }
}
/// Rename a tag in place (kanban t_21b29b36). The id never changes, so every contact already
/// carrying it keeps it and every automation that names it keeps firing — the dialog says so.
function tgRenameTag(id) {
  const t = TG_TAGS[id] || {};
  showModal('Rename tag',
    '<div class="form-group"><label>Name</label><input type="text" id="tgRenameInput" value="' + escapeHtmlAttr(t.name || '') + '" autofocus></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">The tag keeps its id: contacts already carrying it keep it, and automations that name it keep firing.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="tgRenameSave">Save</button>');
  document.getElementById('tgRenameSave').onclick = async function () {
    const name = (document.getElementById('tgRenameInput').value || '').trim();
    if (!name) { toast('A tag needs a name', 'error'); return; }
    try {
      await API.patch('/v1/tags/' + encodeURIComponent(id), { name: name });
      closeModal(); toast('Tag renamed', 'success');
      TG_USAGE = id; loadTagsTab();
    } catch (e) { toast('Could not rename it: ' + (e.message || e), 'error'); }
  };
}
/// Assign a tag from the Tags screen (kanban t_21b29b36): pick a contact, POST
/// /api/v1/contacts/:id/tags. The same route the API and the MCP door use.
async function tgAssignTag(id) {
  const t = TG_TAGS[id] || {};
  let contacts = [];
  try { contacts = famList(await API.get('/contacts?per_page=200'), 'contacts'); } catch (_) {}
  if (!contacts.length) { toast('No contacts yet — add one on the Contacts tab first', 'error'); return; }
  showModal('Assign “' + escapeHtml(t.name || 'this tag') + '”',
    '<div class="form-group"><label>Contact</label><select id="tgAssignContact">' +
      contacts.slice(0, 200).map(function (c) {
        const nm = c.name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
        return '<option value="' + escapeHtmlAttr(String(c.id)) + '">' + escapeHtml(nm) + '</option>';
      }).join('') + '</select></div>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0">Applying a tag starts whatever the tag triggers — the panel behind this dialog lists it.</p>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="tgAssignGo">Assign</button>');
  document.getElementById('tgAssignGo').onclick = async function () {
    const cid = document.getElementById('tgAssignContact').value;
    if (!cid) return;
    try {
      await API.post('/v1/contacts/' + encodeURIComponent(cid) + '/tags', { tag_id: id });
      closeModal(); toast('Tag assigned', 'success');
      TG_USAGE = id; loadTagsTab();
    } catch (e) { toast('Could not assign it: ' + (e.message || e), 'error'); }
  };
}
function tgToggleExclusive(id, on) {
  API.patch('/v1/tags/categories/' + id, { is_exclusive: on })
    .then(function () {
      toast(on ? 'One tag at a time from now on.' : 'Several tags from this category allowed.', 'success');
      loadTagsTab();
    })
    .catch(function (e) { toast('Could not change: ' + e.message, 'error'); });
}
function tgDeleteCategory(id) {
  confirmThen('Delete this category? Tags keep their name but lose the grouping.', function () {
    API.del('/v1/tags/categories/' + id)
      .then(function () { toast('Category deleted', 'success'); loadTagsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}
function tgDeleteTag(id) {
  confirmThen('Delete this tag?', function () {
    API.del('/v1/tags/' + id)
      .then(function () { toast('Tag deleted', 'success'); loadTagsTab(); })
      .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
  });
}

// ── Tags on a contact (assign / unassign / read the entity's tags) ──────────
// ── CSV import / export — guide.html §19 (kanban t_d1b3f5c4) ────────────────
// The API is POST /api/csv/preview, POST /api/csv/import/contacts and
// GET /api/csv/export/contacts. API.call() is JSON-only (it prefixes /api and
// JSON.stringify()s the body), so these talk to the CSV routes with a raw
// fetch and carry the tenant's own bearer token.
let CT_CSV_PENDING = null;

const CT_CSV_FIELDS = [
  ['first_name', ['firstname', 'givenname', 'fname']],
  ['last_name', ['lastname', 'surname', 'familyname', 'lname']],
  ['email', ['email', 'emailaddress', 'mail']],
  ['phone', ['phone', 'phonenumber', 'mobile', 'tel', 'telephone']],
  ['title', ['title', 'jobtitle', 'position']],
  ['company', ['company', 'companyname', 'organization', 'organisation']],
  ['notes', ['notes', 'note', 'comments']],
  ['address_line1', ['address', 'addressline1', 'street']],
  ['city', ['city', 'town']],
  ['state', ['state', 'province', 'region']],
  ['postal_code', ['postalcode', 'zip', 'zipcode']],
  ['country', ['country']]
];

function ctCsvNorm(s) { return String(s || '').toLowerCase().replace(/[^a-z0-9]/g, ''); }

function ctCsvMap(headers) {
  const used = {};
  const out = [];
  headers.forEach(function (h) {
    const n = ctCsvNorm(h);
    let field = null;
    CT_CSV_FIELDS.forEach(function (pair) {
      if (field || used[pair[0]]) return;
      if (ctCsvNorm(pair[0]) === n || pair[1].indexOf(n) >= 0) field = pair[0];
    });
    if (field) { used[field] = true; out.push({ csv_header: String(h), contact_field: field }); }
  });
  return out;
}

async function ctCsvFetch(path, opts) {
  const o = opts || {};
  o.headers = Object.assign({}, o.headers || {}, { Authorization: 'Bearer ' + STATE.token });
  const res = await fetch('/api/csv/' + path, o);
  if (res.status === 401) { logout(true); throw new Error('Session expired'); }
  if (!res.ok) {
    let msg = 'HTTP ' + res.status;
    try { const e = await res.json(); if (typeof e.message === 'string') msg = e.message; } catch (_) {}
    throw new Error(msg);
  }
  return res;
}

function ctCsvPreviewBody(headers, map, sample) {
  const mapped = {};
  map.forEach(function (m) { mapped[m.csv_header] = m.contact_field; });
  let chips = '';
  headers.forEach(function (h) {
    const f = mapped[h];
    chips += '<span class="badge ' + (f ? 'badge-success' : 'badge-muted') +
      '" style="margin:2px;display:inline-block">' + escapeHtml(h) +
      (f ? ' &rarr; ' + escapeHtml(f) : ' (skipped)') + '</span>';
  });
  let table = '';
  if (sample && sample.length) {
    table = '<div class="table-wrap" style="margin-top:12px"><table><thead><tr>' +
      headers.map(function (h) { return '<th>' + escapeHtml(h) + '</th>'; }).join('') +
      '</tr></thead><tbody>' +
      sample.map(function (r) {
        return '<tr>' + headers.map(function (_, i) {
          return '<td>' + escapeHtml(r[i] || '') + '</td>';
        }).join('') + '</tr>';
      }).join('') + '</tbody></table></div>';
  }
  return '<p style="margin:0 0 8px">CoreSwift read the header row. Columns map like this; unmatched ones are skipped.</p>' +
    '<div>' + chips + '</div>' + table +
    '<p style="margin:12px 0 0;color:var(--text-secondary)">Up to 500 rows per import.</p>';
}

function ctCsvImportPick() {
  let inp = document.getElementById('ctCsvFile');
  if (!inp) {
    inp = document.createElement('input');
    inp.type = 'file';
    inp.accept = '.csv,text/csv';
    inp.id = 'ctCsvFile';
    inp.style.display = 'none';
    document.body.appendChild(inp);
    inp.addEventListener('change', function () {
      if (inp.files && inp.files[0]) ctCsvPreview(inp.files[0]);
    });
  }
  inp.value = '';
  inp.click();
}

async function ctCsvPreview(file) {
  CT_CSV_PENDING = null;
  showModal('Import contacts from CSV',
    '<div id="ctCsvBody"><div class="loading-wrap"><div class="spinner"></div> Reading ' +
      escapeHtml(file.name) + '...</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="ctCsvGo" disabled onclick="ctCsvImport()">Import</button>');
  const fd = new FormData();
  fd.append('file', file);
  const body = document.getElementById('ctCsvBody');
  let d;
  try {
    d = await (await ctCsvFetch('preview', { method: 'POST', body: fd })).json();
  } catch (e) {
    if (body) body.innerHTML = icErr('Could not read the CSV', e.message);
    return;
  }
  const headers = (d && d.headers) || [];
  const map = ctCsvMap(headers);
  if (body && !map.length) {
    body.innerHTML = icErr('No importable columns found',
      'None of these headers match a contact field: ' + headers.join(', '));
    return;
  }
  CT_CSV_PENDING = { file: file, map: map };
  if (body) body.innerHTML = ctCsvPreviewBody(headers, map, (d && d.sample_rows) || []);
  const go = document.getElementById('ctCsvGo');
  if (go) go.disabled = false;
}

async function ctCsvImport() {
  if (!CT_CSV_PENDING) return;
  const fd = new FormData();
  fd.append('file', CT_CSV_PENDING.file);
  fd.append('mappings', JSON.stringify(CT_CSV_PENDING.map));
  const body = document.getElementById('ctCsvBody');
  if (body) body.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Importing...</div>';
  let d;
  try {
    d = await (await ctCsvFetch('import/contacts', { method: 'POST', body: fd })).json();
  } catch (e) {
    if (body) body.innerHTML = icErr('Import failed', e.message);
    return;
  }
  closeModal();
  CT_CSV_PENDING = null;
  toast('Imported ' + d.imported + ' contact' + (d.imported === 1 ? '' : 's') +
    (d.skipped ? ' (' + d.skipped + ' skipped)' : ''), d.skipped ? 'info' : 'success');
  if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
}

async function csvExportContacts() {
  try {
    const res = await ctCsvFetch('export/contacts');
    const blob = await res.blob();
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'contacts_export.csv';
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(function () { URL.revokeObjectURL(a.href); }, 2000);
    toast('Contacts exported', 'success');
  } catch (e) {
    toast('Export failed: ' + e.message, 'error');
  }
}

// kanban t_65f5eed1 — THE CONTACT CARD IS NOT A WALL OF TAGS. The card shows the first 3 tags
// and the TRUE total ("See all 12 tags"); pressing that expands the same list in place — nothing
// navigates away and the link timeline below stays visible without expanding. The count is
// `mine.length`, i.e. every tag assigned to the contact, not the hidden remainder.
const CT_TAG_PREVIEW = 3;
let CT_TAGS_MINE = [];
let CT_TAGS_EXPANDED = false;

function ctTagBadgesHtml(cid) {
  const mine = CT_TAGS_MINE || [];
  if (!mine.length) return '<span class="config-desc">No tags on this contact yet.</span>';
  const shown = CT_TAGS_EXPANDED ? mine : mine.slice(0, CT_TAG_PREVIEW);
  let h = shown.map(function (m) {
    return '<span class="badge" style="background:' + escapeHtmlAttr(m.color || '#6366f1') +
      ';color:' + csBadgeInk(m.color) + ';padding:6px 12px">' + escapeHtml(m.name || m.tag_id) +
      (m.assignment_id ? ' <a href="#" style="color:inherit" onclick="ctUnassignTag(\'' +
        escapeHtmlAttr(cid) + '\',\'' + escapeHtmlAttr(m.assignment_id) +
        '\');return false" title="Remove tag">✕</a>' : '') +
      '</span>';
  }).join('');
  if (mine.length > CT_TAG_PREVIEW) {
    h += '<a href="#" id="ctTagsToggle" role="button" style="align-self:center;font-size:13px;white-space:nowrap" ' +
      'onclick="ctToggleTags(\'' + escapeHtmlAttr(cid) + '\');return false">' +
      (CT_TAGS_EXPANDED ? 'Show fewer tags' : 'See all ' + mine.length + ' tags') + '</a>';
  }
  return h;
}

function ctToggleTags(cid) {
  CT_TAGS_EXPANDED = !CT_TAGS_EXPANDED;
  const el = document.getElementById('ctTagBadges');
  if (el) el.innerHTML = ctTagBadgesHtml(cid);
}

async function ctOpenTags(cid) {
  CT_TAGS_EXPANDED = false;
  CT_TAGS_MINE = [];
  showModal('Tags on this contact',
    '<div id="ctTagsBody"><div class="loading-wrap"><div class="spinner"></div> Loading tags...</div></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
  let who = '';
  try { const c = await API.get('/contacts/' + encodeURIComponent(cid));
        who = (c && (c.name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim())) || ''; } catch (e) {}
  const title = document.querySelector('#modalContainer h3');
  if (title && who) title.textContent = 'Tags — ' + who;
  await ctLoadTags(cid);
}

async function ctLoadTags(cid) {
  const body = document.getElementById('ctTagsBody');
  if (!body) return;
  let all = [], mine = [];
  try {
    all = famList(await API.get('/v1/tags'), 'tags');
    const d = await API.get('/v1/tags/entity/contact/' + encodeURIComponent(cid));
    mine = (d && (d.assignments || d.tags)) || [];
    if (d && d.assignments) {
      // `assignments` carries the assignment id the DELETE route needs; `tags` is the
      // tag rows themselves (kept unchanged for existing consumers).
      mine = d.assignments.map(function (a) {
        const t = (d.tags || []).filter(function (x) { return x.id === a.tag_id; })[0] || {};
        return { assignment_id: a.id, tag_id: a.tag_id, id: a.tag_id, name: t.name, color: t.color };
      });
    } else {
      mine = mine.map(function (t) { return { assignment_id: null, tag_id: t.id, id: t.id, name: t.name, color: t.color }; });
    }
  } catch (e) { body.innerHTML = icErr('Could not read tags', e.message); return; }

  const assignedIds = mine.map(function (m) { return m.tag_id; });
  const avail = all.filter(function (t) { return assignedIds.indexOf(t.id) < 0; });
  CT_TAGS_MINE = mine;
  body.innerHTML =
    '<div id="ctTagBadges" style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:12px">' +
      ctTagBadgesHtml(cid) +
    '</div>' +
    '<div style="display:flex;gap:8px;align-items:flex-end">' +
      '<div style="flex:1"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Add a tag</label>' +
      '<select id="ctTagPick">' + (avail.length
        ? avail.map(function (t) { return '<option value="' + escapeHtmlAttr(t.id) + '">' + escapeHtml(t.name) + '</option>'; }).join('')
        : '<option value="">No tags left to add</option>') + '</select></div>' +
      '<button class="btn btn-primary btn-sm" id="ctTagAdd"' + (avail.length ? '' : ' disabled') + '>Assign</button>' +
    '</div>' +
    (all.length ? '' : '<p style="color:var(--text-secondary);margin-top:10px">No tags exist yet — create some on the Tags tab.</p>') +
    // kanban t_30de16b1: the contact record shows the links they clicked and the automations
    // they were entered into (and why), alongside their tags.
    '<div id="ctLinkActivity" style="margin-top:16px;border-top:1px solid var(--border);padding-top:12px">' +
      '<div class="loading-wrap" style="padding:8px"><div class="spinner"></div> Loading link activity...</div></div>';
  const add = document.getElementById('ctTagAdd');
  if (add) add.addEventListener('click', function () {
    const sel = document.getElementById('ctTagPick');
    if (sel && sel.value) ctAssignTag(cid, sel.value);
  });
  ctLoadLinkActivity(cid);
}

async function ctLoadLinkActivity(cid) {
  const el = document.getElementById('ctLinkActivity');
  if (!el) return;
  let d;
  try { d = await API.get('/tracked-links/contact/' + encodeURIComponent(cid) + '/activity'); }
  catch (e) { el.innerHTML = '<div class="config-desc">Could not load link activity: ' + escapeHtml(e.message) + '</div>'; return; }
  const tl = (d && Array.isArray(d.timeline)) ? d.timeline : [];
  let html = '<h4 style="margin:0 0 4px">Timeline</h4>' +
    '<p style="color:var(--text-secondary);font-size:12px;margin:0 0 8px">Every click, completion and automation entry for this contact, oldest first — the reason and the time are on each line.</p>';
  if (tl.length) {
    html += '<div id="ctTimeline">' + tl.map(function (e) {
      const when = e.at ? new Date(e.at).toLocaleString() : '—';
      const mark = e.kind === 'click' ? 'Click' : e.kind === 'completion' ? 'Completed' :
        e.kind === 'tag_replaced' ? 'Tag replaced' : e.kind === 'automation' ? 'Automation' : String(e.kind || '');
      const colour = e.kind === 'completion' ? '#059669' : e.kind === 'automation' ? '#6366f1' :
        e.kind === 'tag_replaced' ? '#b45309' : '#64748b';
      const extra = (e.kind === 'automation' && e.exited_at)
        ? ' · stopped ' + new Date(e.exited_at).toLocaleString() +
          (e.exit_reason ? ' (' + e.exit_reason + ')' : '')
        : '';
      return '<div class="ct-tl-row" style="display:flex;gap:10px;padding:6px 0;border-bottom:1px solid var(--border)">' +
        '<div style="min-width:150px;color:var(--text-secondary);font-size:12px">' + escapeHtml(when) + '</div>' +
        '<div style="flex:1;font-size:13px">' +
          '<span class="badge" style="background:' + colour + ';color:#fff;margin-right:6px">' + escapeHtml(mark) + '</span>' +
          '<strong>' + escapeHtml(String(e.label || '')) + '</strong>' +
          (e.detail ? ' — ' + escapeHtml(String(e.detail)) : '') +
          escapeHtml(extra) +
        '</div></div>';
    }).join('') + '</div>';
  } else {
    html += '<div class="config-desc">No tracked-link clicks on this contact yet.</div>';
  }
  el.innerHTML = html;
}

async function ctAssignTag(cid, tagId) {
  try {
    await API.post('/v1/contacts/' + encodeURIComponent(cid) + '/tags', { tag_id: tagId });
    toast('Tag assigned', 'success');
  } catch (e) { toast('Could not assign: ' + e.message, 'error'); }
  await ctLoadTags(cid);
  if (typeof loadTagsTab === 'function' && document.getElementById('tagsTable')) loadTagsTab();
}

async function ctUnassignTag(cid, assignmentId) {
  try {
    await API.del('/v1/tags/assign/' + encodeURIComponent(assignmentId));
    toast('Tag removed', 'success');
  } catch (e) { toast('Could not remove: ' + e.message, 'error'); }
  await ctLoadTags(cid);
  if (typeof loadTagsTab === 'function' && document.getElementById('tagsTable')) loadTagsTab();
}
/* The "Switch to CoreSwift" upload importer (its own page at /import; the app serves it and it
   signs in with the console's own bearer token). */
function ctOpenImporter() { window.open('/import', '_blank', 'noopener'); }

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['contacts'] = () => {
    return pageHeader('Contacts', 'Manage your contacts and leads',
      '<button class="btn btn-primary btn-sm" onclick="showAddContactModal()">+ Add Contact</button>' +
      '<button class="btn btn-secondary btn-sm" onclick="ctCsvImportPick()">⬆ Import CSV</button>' +
      '<button class="btn btn-secondary btn-sm" onclick="ctOpenImporter()" title="Bring contacts from another CRM: match your columns, preview every row, undo any time">⇄ Switch from another CRM</button>' +
      '<button class="btn btn-secondary btn-sm" onclick="csvExportContacts()">⬇ Export CSV</button>') +
    '<div class="search-bar"><input type="text" id="contactsSearch" placeholder="Search contacts..." oninput="ctSearch(this.value)"></div>' +
    '<div id="contactsTable"><div class="loading-wrap"><div class="spinner"></div> Loading contacts...</div></div>' +
    '<div id="contactsPager"></div>' +
    '<div id="ctFieldsWrap" style="margin-top:16px"></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_RENDERERS['companies'] = () => {
    return pageHeader('Companies', 'Organizations in your CRM',
      '<button class="btn btn-primary btn-sm" onclick="showAddCompanyModal()">+ Add Company</button>') +
    '<div class="search-bar"><input type="text" placeholder="Search companies..." oninput="filterCompanies(this.value)"></div>' +
    '<div id="companiesTable"><div class="loading-wrap"><div class="spinner"></div> Loading companies...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['contacts'] = async () => {
    // SERVER-PAGED list (2026-12-01). This loader used to fetch `/contacts` with no page
    // argument and render `contacts.slice(0, 50)`, so an account with more than 50 contacts
    // could never SEE or SEARCH the rest: the table stopped at 50 and the search box filtered
    // only the rows already on screen. GET /api/contacts now answers `total` beside the page,
    // and the search box asks the server (/contacts/search) instead of hiding DOM rows.
    const contactsTableEl = document.getElementById('contactsTable');
    if (!contactsTableEl) return;
    CT_STATE.page = 1;
    await ctLoadContacts();
    ctLoadFields();
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['companies'] = async () => {
    const companiesTableEl = document.getElementById('companiesTable');
    if (!companiesTableEl) return;
    try {
      const companies = famList(await API.get('/companies'), 'companies');
      let rows = [];
      if (Array.isArray(companies)) {
        rows = companies.slice(0, 50).map(c => [
          `<span style="cursor:pointer;text-decoration:underline" title="Open this company" onclick="viewCompany('${c.id}')">${escapeHtml(c.name || '—')}</span>`,
          escapeHtml(c.industry || '—'),
          escapeHtml(c.email || '—'),
          escapeHtml(c.website || '—'),
          c.contact_count || c.contacts_count || '0',
          // The Status cell that used to sit here is gone: it rendered `c.status || 'active'`,
          // a key GET /api/companies has never returned — `companies` has no `status` column and
          // `Company` (src/companies/models.rs) has no `status` field — so the badge showed the same
          // muted text on every row of every tenant. It is deliberately NOT re-fed from `is_active`:
          // the list (src/companies/handlers.rs:21) filters `WHERE is_active = true`, so a rendered
          // row is active by construction and a PATCH that clears it makes the row leave the table
          // (measured live). Removing the column is the honest arm (kanban t_4b1081bf).
          `<button class="btn btn-ghost btn-xs" onclick="viewCompany('${c.id}')">View</button>` +
          ` <button class="btn btn-ghost btn-xs" onclick="editCompany('${c.id}')">Edit</button>` +
          ` <button class="btn btn-ghost btn-xs" data-del-company="${escapeHtml(c.id)}" data-del-name="${escapeHtml(c.name || '')}" style="color:var(--error)" onclick="deleteCompany(this)">Delete</button>`
        ]);
      }
      companiesTableEl.innerHTML = dataTable(
        ['Name','Industry','Email','Website','Contacts',''], rows,
        'No companies yet. Add your first company.'
      );
    } catch(e) {
      companiesTableEl.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">${escapeHtml(readFailed('your companies'))}</p></div></div>`;
    }
  };

/* A money value as a person reads it. Deals carry their own currency. */
function coMoney(v, cur) {
  if (v === null || v === undefined || v === '') return '—';
  const n = Number(v);
  if (!isFinite(n)) return '—';
  const code = (cur || 'USD').toUpperCase();
  try {
    return n.toLocaleString(undefined, { style: 'currency', currency: code, maximumFractionDigits: 2 });
  } catch (e) {
    return code + ' ' + n.toFixed(2);
  }
}

/* The company's own page — WHO WORKS HERE and WHAT IS BEING SOLD TO THEM.
   The Companies tab used to end at a count and an Edit modal, so the people behind the number and
   the deals attached to the organisation could not be reached from the company itself.
   GET /api/companies/{id} carries both lists (src/companies/handlers.rs::get): one round trip. */
async function viewCompany(id) {
  let c;
  try { c = await API.get('/companies/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load company: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Company not found', 'error'); return; }

  const people = Array.isArray(c.contacts) ? c.contacts : [];
  const deals = Array.isArray(c.deals) ? c.deals : [];

  const facts = [c.industry, c.website, c.phone, c.email]
    .filter(v => v && String(v).trim())
    .map(v => escapeHtml(String(v)))
    .join(' · ');
  const head = '<div style="margin-bottom:12px;color:var(--text-secondary)">' +
    (facts || 'No company details yet.') + '</div>' +
    '<div style="margin-bottom:16px">' +
    '<strong>' + people.length + '</strong> ' + (people.length === 1 ? 'contact' : 'contacts') +
    ' · <strong>' + (c.open_deal_count || 0) + '</strong> open ' +
    ((c.open_deal_count === 1) ? 'deal' : 'deals') +
    ' worth <strong>' + coMoney(c.open_deal_value, (deals[0] && deals[0].currency) || 'USD') + '</strong>' +
    '</div>';

  const peopleRows = people.map(p => {
    const name = ((p.first_name || '') + ' ' + (p.last_name || '')).trim() || '—';
    return [
      escapeHtml(name),
      escapeHtml(p.title || '—'),
      escapeHtml(p.email || '—'),
      escapeHtml(p.phone || '—'),
      '<button class="btn btn-ghost btn-xs" onclick="closeModal();editContact(\'' + p.id + '\')">Open</button>'
    ];
  });
  const peopleHtml = peopleRows.length
    ? dataTable(['Name', 'Title', 'Email', 'Phone', ''], peopleRows, '')
    : '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">No contacts are linked to this company yet. A contact whose company name is this one appears here.</p></div></div>';

  const dealRows = deals.map(d => [
    escapeHtml(d.name || '—'),
    escapeHtml(d.stage_name || '—'),
    escapeHtml(coMoney(d.value, d.currency)),
    d.is_won ? 'Won' : (d.is_lost ? 'Lost' : 'Open'),
    escapeHtml(d.expected_close_date || '—')
  ]);
  const dealsHtml = dealRows.length
    ? dataTable(['Deal', 'Stage', 'Value', 'Status', 'Expected close'], dealRows, '')
    : '<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">No deals for this company yet. A deal created with this company attached is listed here.</p></div></div>';

  showModal(escapeHtml(c.name || 'Company'),
    head + '<h4 style="margin:4px 0 8px">People</h4>' + peopleHtml +
    '<h4 style="margin:18px 0 8px">Deals</h4>' + dealsHtml,
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-primary btn-sm" onclick="closeModal();editCompany(\'' + c.id + '\')">Edit company</button>',
    true);
}
window.viewCompany = viewCompany;

// ── CALL HISTORY ON THE CONTACT CARD (kanban t_60fb3c21) ──────────────────────────────────────────
// Every result logged from the "Call today" screen, newest first. The same rows the contact's
// timeline endpoint (/api/contacts/:id/timeline, kind:"call") returns. Read-only: this block never
// writes; the result is saved on the Call today screen.
async function ctCallHistoryHtml(id) {
  let d;
  try { d = await API.get('/call-list/contact/' + encodeURIComponent(id)); }
  catch (e) { return ''; }
  const rows = Array.isArray(d && d.results) ? d.results : [];
  let h = '<div style="margin-top:16px;border-top:1px solid rgba(128,128,128,.25);padding-top:12px">' +
    '<h4 style="margin:0 0 6px">Call history</h4>';
  if (!rows.length) {
    h += '<p style="margin:0;color:var(--text-secondary)">No calls logged on this contact yet. ' +
      'Results come here from the Call today screen.</p>';
  } else {
    h += dataTable(['Result', 'When', 'Call back on', 'Note'], rows.map(function (r) {
      return [
        escapeHtml(r.outcome_label || r.outcome || '—'),
        escapeHtml(r.created_at ? new Date(r.created_at).toLocaleString() : '—'),
        escapeHtml(r.callback_on || '—'),
        escapeHtml(r.note || '—')
      ];
    }), '');
  }
  if (d && d.not_interested) {
    h += '<p style="margin:8px 0 0;color:var(--text-secondary)">Marked not interested: Sales follow-up ' +
      'stopped and they stay off the call list until a later result says otherwise.</p>';
  }
  h += '</div>';
  return h;
}


// ── MESSAGE CAP BLOCK on the contact card (kanban t_3381e438) ────────────────────────────────
// Read-only: the counts this person's automated messages have used (across channels), the four
// cap numbers, and the Held by message cap / Dropped / Skipped notes written on their timeline.
async function ctMessageCapHtml(id) {
  let d;
  try { d = await API.get('/message-cap/contact/' + encodeURIComponent(id)); }
  catch (e) { return ''; }
  if (!d || !d.caps || !d.usage) return '';
  const c = d.caps, u = d.usage;
  const notes = Array.isArray(d.notes) ? d.notes : [];
  let h = '<div style="margin-top:16px;border-top:1px solid rgba(128,128,128,.25);padding-top:12px">' +
    '<h4 style="margin:0 0 6px">Message cap</h4>' +
    '<p style="margin:0;color:var(--text-secondary)">Last 24 hours: ' + u.last_24h + ' of ' + c.daily_max +
    ' messages (' + u.sms_24h + ' of ' + c.sms_daily_max + ' text' + (c.sms_daily_max === 1 ? '' : 's') + ') ' +
    '\u00b7 Last 7 days: ' + u.last_7d + ' of ' + c.weekly_max + ' messages (' + u.sms_7d + ' of ' +
    c.sms_weekly_max + ' text' + (c.sms_weekly_max === 1 ? '' : 's') + '). ' +
    'Service messages and messages you write by hand do not count.</p>';
  if (notes.length) {
    h += '<div style="margin-top:6px">' + notes.slice(0, 8).map(function (n) {
      return '<div style="font-size:12px;color:var(--text-secondary)"><strong>' + escapeHtml(n.title || '') + '</strong>' +
        (n.detail ? ' \u2014 ' + escapeHtml(n.detail) : '') +
        (n.created_at ? ' <span style="opacity:.75">\u00b7 ' + escapeHtml(new Date(n.created_at).toLocaleString()) + '</span>' : '') +
        '</div>';
    }).join('') + '</div>';
  } else {
    h += '<p style="margin:6px 0 0;color:var(--text-secondary)">No message from an automation has been held for this person.</p>';
  }
  h += '</div>';
  return h;
}
