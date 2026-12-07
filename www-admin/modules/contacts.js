/* CoreSwift ADMIN console module: contacts
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */


function icErr(title, msg) {
  const upgrade = /payment required|forbidden|not entitled/i.test(msg || '')
    ? ' This module may be switched off on your plan — check <strong>Features &amp; Plans</strong>.'
    : '';
  return '<div class="card"><div class="card-body"><p style="color:var(--error);margin:0">' +
    escapeHtml(title) + ': ' + escapeHtml(msg || 'request failed') + upgrade + '</p></div></div>';
}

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
    '<div class="form-group"><label>City</label><input type="text" id="ctAddCity" placeholder="Miami"></div>' +
    '<div class="form-group"><label>State</label><input type="text" id="ctAddState" placeholder="FL"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="contact-create" onclick="saveNewContact()">Save</button>');
}

function ctModalValue(id) { const el = document.getElementById(id); return el ? el.value.trim() : ''; }

async function saveNewContact() {
  const first = ctModalValue('ctAddFirst'), last = ctModalValue('ctAddLast');
  if (!first || !last) { toast('First and last name are required', 'error'); return; }
  const body = { first_name: first, last_name: last };
  const email = ctModalValue('ctAddEmail'), phone = ctModalValue('ctAddPhone'), company = ctModalValue('ctAddCompany');
  if (email) body.email = email;
  if (phone) body.phone = phone;
  if (company) body.company = company;
  // Where the contact is (kanban: platform-admin parity) — the contact record has carried
  // city/state all along, every imported lead arrives with them, and the tenant console's
  // own Add Contact form already sends both; this console could not record them at all.
  const city = ctModalValue('ctAddCity'), state = ctModalValue('ctAddState');
  if (city) body.city = city;
  if (state) body.state = state;
  try {
    await ctCreateContact(body);
  } catch (e) {
    toast('Create failed: ' + e.message, 'error');
  }
}
// POST /api/contacts, then ASK when the address is already in the workspace. The server merges by
// email only for an explicit ?merge=true; without it the create door answers 409 with the existing
// contact, so the form offers "open that contact" or "update them" instead of silently renaming a
// lead and saying "Contact created" (measured 2026-12-07 on a real inbound lead).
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
async function ctCreateContact(body) {
  const out = await ctPostContact(body, false);
  if (out.status === 409 && out.data && out.data.existing) {
    const ex = out.data.existing;
    const who = (((ex.first_name || '') + ' ' + (ex.last_name || '')).trim()) || ex.email || 'another contact';
    CT_PENDING_MERGE = body;
    showModal('That email already has a contact',
      '<p style="color:var(--text-secondary);font-size:13px;margin-top:0">' +
        escapeHtml(ex.email || '') + ' belongs to <strong>' + escapeHtml(who) + '</strong> in this workspace.</p>' +
      '<p style="color:var(--text-secondary);font-size:13px">Open that contact to edit them, or update it with ' +
        'what you typed here.</p>',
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
  throw new Error((out.data && (out.data.message || (typeof out.data.error === 'string' ? out.data.error : ''))) || ('HTTP ' + out.status));
}
function ctOpenExisting(id) {
  closeModal();
  CT_PENDING_MERGE = null;
  if (typeof editContact === 'function') editContact(id);
}
async function ctMergeExisting() {
  if (!CT_PENDING_MERGE) { closeModal(); return; }
  try {
    const out = await ctPostContact(CT_PENDING_MERGE, true);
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
async function editContact(id) {
  let c;
  try { c = await API.get('/contacts/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not load contact: ' + e.message, 'error'); return; }
  if (!c || !c.id) { toast('Contact not found', 'error'); return; }
  CT_EDIT_ID = id;
  showModal('Edit Contact',
    '<div class="form-group"><label>First name *</label><input type="text" id="ctEditFirst" value="' + escapeHtmlAttr(c.first_name || '') + '"></div>' +
    '<div class="form-group"><label>Last name *</label><input type="text" id="ctEditLast" value="' + escapeHtmlAttr(c.last_name || '') + '"></div>' +
    '<div class="form-group"><label>Email</label><input type="email" id="ctEditEmail" value="' + escapeHtmlAttr(c.email || '') + '"></div>' +
    '<div class="form-group"><label>Phone</label><input type="text" id="ctEditPhone" value="' + escapeHtmlAttr(c.phone || '') + '"></div>' +
    '<div class="form-group"><label>Company</label><input type="text" id="ctEditCompany" value="' + escapeHtmlAttr(c.company || '') + '"></div>' +
    '<div class="form-group"><label>City</label><input type="text" id="ctEditCity" value="' + escapeHtmlAttr(c.city || '') + '"></div>' +
    '<div class="form-group"><label>State</label><input type="text" id="ctEditState" value="' + escapeHtmlAttr(c.state || '') + '"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-danger btn-sm" data-ops="contact-delete-from-editor" onclick="deleteContactFromEditor()">Delete</button>' +
    '<button class="btn btn-primary btn-sm" data-ops="contact-update" onclick="saveContactEdit()">Save</button>');
}

async function saveContactEdit() {
  const id = CT_EDIT_ID;
  if (!id) { toast('No contact selected', 'error'); return; }
  const first = ctModalValue('ctEditFirst'), last = ctModalValue('ctEditLast');
  if (!first || !last) { toast('First and last name are required', 'error'); return; }
  try {
    await API.patch('/contacts/' + encodeURIComponent(id), {
      first_name: first, last_name: last,
      email: ctModalValue('ctEditEmail'), phone: ctModalValue('ctEditPhone'),
      company: ctModalValue('ctEditCompany'),
      city: ctModalValue('ctEditCity'), state: ctModalValue('ctEditState'),
    });
    closeModal();
    toast('Contact updated', 'success');
    if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
  } catch (e) {
    toast('Update failed: ' + e.message, 'error');
  }
}

// Remove a contact from the platform-admin console (kanban: platform-admin parity). The tenant
// console has had this in its own editor since t_fbb30c16; here there was NO delete path at all —
// a contact imported with a bad address or created by mistake could only be corrected, never
// removed, from this console. `DELETE /api/contacts/{id}` is the same route the tenant console
// calls, so the permission model is unchanged.
function deleteContactFromEditor() {
  const id = CT_EDIT_ID;
  if (!id) { toast('No contact selected', 'error'); return; }
  if (!confirm('Delete this contact? This removes the record for good.')) return;
  API.del('/contacts/' + encodeURIComponent(id))
    .then(function () {
      closeModal();
      CT_EDIT_ID = null;
      toast('Contact deleted', 'success');
      if (typeof TAB_LOADERS !== 'undefined' && TAB_LOADERS['contacts']) TAB_LOADERS['contacts']();
    })
    .catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}

async function ctOpenTags(cid) {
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
    all = famList(await API.get('/tags'), 'tags');
    const d = await API.get('/tags/entity/contact/' + encodeURIComponent(cid));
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
  body.innerHTML =
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:12px">' +
      (mine.length ? mine.map(function (m) {
        return '<span class="badge" style="background:' + escapeHtmlAttr(m.color || 'var(--accent-subtle)') +
          ';color:#fff;padding:6px 12px">' + escapeHtml(m.name || m.tag_id) +
          (m.assignment_id ? ' <a href="#" onclick="ctUnassignTag(\'' + escapeHtmlAttr(cid) + '\',\'' +
            escapeHtmlAttr(m.assignment_id) + '\');return false" title="Remove tag">✕</a>' : '') +
          '</span>';
      }).join('') : '<span class="config-desc">No tags on this contact yet.</span>') +
    '</div>' +
    '<div style="display:flex;gap:8px;align-items:flex-end">' +
      '<div style="flex:1"><label style="display:block;font-size:.8rem;color:var(--text-secondary);margin-bottom:6px">Add a tag</label>' +
      '<select id="ctTagPick">' + (avail.length
        ? avail.map(function (t) { return '<option value="' + escapeHtmlAttr(t.id) + '">' + escapeHtml(t.name) + '</option>'; }).join('')
        : '<option value="">No tags left to add</option>') + '</select></div>' +
      '<button class="btn btn-primary btn-sm" id="ctTagAdd"' + (avail.length ? '' : ' disabled') + '>Assign</button>' +
    '</div>' +
    (all.length ? '' : '<p style="color:var(--text-secondary);margin-top:10px">No tags exist yet — create some on the Tags tab.</p>');
  const add = document.getElementById('ctTagAdd');
  if (add) add.addEventListener('click', function () {
    const sel = document.getElementById('ctTagPick');
    if (sel && sel.value) ctAssignTag(cid, sel.value);
  });
}

async function ctAssignTag(cid, tagId) {
  try {
    await API.post('/tags/assign', { tag_id: tagId, entity_type: 'contact', entity_id: cid });
    toast('Tag assigned', 'success');
  } catch (e) { toast('Could not assign: ' + e.message, 'error'); }
  await ctLoadTags(cid);
  if (typeof loadTagsTab === 'function' && document.getElementById('tagsTable')) loadTagsTab();
}

async function ctUnassignTag(cid, assignmentId) {
  try {
    await API.del('/tags/assign/' + encodeURIComponent(assignmentId));
    toast('Tag removed', 'success');
  } catch (e) { toast('Could not remove: ' + e.message, 'error'); }
  await ctLoadTags(cid);
  if (typeof loadTagsTab === 'function' && document.getElementById('tagsTable')) loadTagsTab();
}

// Contact/company filters
// ========== CONTACTS: SERVER PAGING + SERVER SEARCH (2026-12-01) ==========
const AD_STATE = { page: 1, per_page: 50, q: '', total: 0, seq: 0 };
let AD_SEARCH_TIMER = null;

function adPagerHtml(total, page, perPage) {
  const pages = Math.max(1, Math.ceil(total / perPage));
  const from = total === 0 ? 0 : (page - 1) * perPage + 1;
  const to = Math.min(page * perPage, total);
  const label = 'Showing ' + from + '\u2013' + to + ' of ' + total + ' contact' + (total === 1 ? '' : 's') +
    (AD_STATE.q ? ' matching \u201c' + escapeHtml(AD_STATE.q) + '\u201d' : '');
  let controls = '';
  if (pages > 1) {
    controls = '<span style="display:flex;gap:8px;align-items:center">' +
      '<button class="btn btn-ghost btn-sm" type="button"' + (page <= 1 ? ' disabled' : '') + ' onclick="adGo(' + (page - 1) + ')">\u2190 Previous</button>' +
      '<span style="font-size:13px;color:var(--text-secondary)">Page ' + page + ' of ' + pages + '</span>' +
      '<button class="btn btn-ghost btn-sm" type="button"' + (page >= pages ? ' disabled' : '') + ' onclick="adGo(' + (page + 1) + ')">Next \u2192</button>' +
      '</span>';
  }
  return '<div class="card" style="margin-top:12px"><div class="card-body" style="display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap">' +
    '<span style="color:var(--text-secondary);font-size:13px">' + label + '</span>' + controls + '</div></div>';
}

async function adLoadContacts() {
  const el = document.getElementById('contactsTable');
  const pager = document.getElementById('contactsPager');
  if (!el) return;
  const seq = ++AD_STATE.seq;
  const q = AD_STATE.q;
  const paging = 'page=' + AD_STATE.page + '&per_page=' + AD_STATE.per_page;
  try {
    const data = q
      ? await API.get('/contacts/search?q=' + encodeURIComponent(q) + '&' + paging)
      : await API.get('/contacts?' + paging);
    if (seq !== AD_STATE.seq) return;
    const contacts = famList(data, 'contacts');
    const list = Array.isArray(contacts) ? contacts : [];
    AD_STATE.total = Number((data && data.total) || list.length) || 0;
    const rows = list.map(c => [
      escapeHtml(c.name || c.full_name || ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || '\u2014'),
      escapeHtml(c.email || '\u2014'),
      escapeHtml(c.phone || '\u2014'),
      escapeHtml(c.company || c.company_name || '\u2014'),
      escapeHtml(([c.city, c.state].filter(Boolean).join(', ')) || '\u2014'),
      `<button class="btn btn-ghost btn-xs" onclick="editContact('${c.id}')">Edit</button> <button class="btn btn-ghost btn-xs" onclick="ctOpenTags('${c.id}')">Tags</button>`
    ]);
    el.innerHTML = dataTable(
      ['Name','Email','Phone','Company','City','Actions'], rows,
      q ? 'No contacts match \u201c' + escapeHtml(q) + '\u201d.' : 'No contacts yet. Add your first contact to get started.'
    );
    if (pager) pager.innerHTML = adPagerHtml(AD_STATE.total, AD_STATE.page, AD_STATE.per_page);
  } catch (e) {
    if (seq !== AD_STATE.seq) return;
    el.innerHTML = `<div class="card"><div class="card-body"><p style="color:var(--text-secondary)">Contacts endpoint: ${escapeHtml(planGateText(e))}</p></div></div>`;
    if (pager) pager.innerHTML = '';
  }
}

function adGo(page) {
  if (!page || page < 1) return;
  AD_STATE.page = page;
  adLoadContacts();
}

function adSearch(value) {
  clearTimeout(AD_SEARCH_TIMER);
  AD_SEARCH_TIMER = setTimeout(() => {
    const q = (value || '').trim();
    if (q === AD_STATE.q) return;
    AD_STATE.q = q;
    AD_STATE.page = 1;
    adLoadContacts();
  }, 300);
}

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
TAB_RENDERERS['contacts'] = () => {
    return pageHeader('Contacts', 'Manage your contacts and leads',
      '<button class="btn btn-primary btn-sm" onclick="showAddContactModal()">+ Add Contact</button>') +
    '<div class="search-bar"><input type="text" id="contactsSearch" placeholder="Search contacts..." oninput="adSearch(this.value)"></div>' +
    '<div id="contactsTable"><div class="loading-wrap"><div class="spinner"></div> Loading contacts...</div></div>' +
    '<div id="contactsPager"></div>';
  };

TAB_LOADERS['contacts'] = async () => {
    // SERVER-PAGED list (2026-12-01). The loader used to fetch `/contacts` with no page
    // argument and render `contacts.slice(0, 50)`, so an account with more than 50 contacts
    // could never see or search the rest. GET /api/contacts answers `total` beside the page
    // and /contacts/search serves the search box (the client-side filter only hid DOM rows).
    const contactsTableEl = document.getElementById('contactsTable');
    if (!contactsTableEl) return;
    AD_STATE.page = 1;
    await adLoadContacts();
  };
