/* CoreSwift console module: bookings
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */



// ===== WHAT A BOOKING DOES TO THE CRM (David, 2026-11-26) =====
// A purchase is several facts at once — the product, the city, "hot lead" — and the person belongs on
// more than one list. So this panel is three arms: tags you type (with {product}/{city}/{calendar}),
// tag CATEGORIES whose whole membership is applied, and the lists the contact joins. Everything here
// is a row you can see and correct; nothing is inferred from a name.
window.bkCaptureOpen = async function (calendarId) {
  const box = document.getElementById('bkCaptureBox');
  if (!box) return;
  box.dataset.calendar = calendarId;
  box.style.display = 'block';
  box.innerHTML = '<p style="color:var(--text-secondary)">Loading…</p>';
  try {
    const d = await API.get('/booking/calendars/' + calendarId + '/capture');
    const tagRows = (d.tags || []).map((t, i) =>
      '<div class="bk-cap-row" style="display:flex;gap:6px;margin-bottom:4px">'
      + '<input class="form-input" data-cap-tag="' + i + '" value="' + escapeHtml(t) + '" style="flex:1">'
      + '<button class="btn btn-ghost btn-xs" onclick="bkCapDropTag(' + i + ')">Remove</button></div>').join('');
    const cats = (d.available_categories || []).map(c => {
      const on = (d.categories || []).some(x => x.id === c.id);
      return '<label style="display:block;font-size:13px"><input type="checkbox" data-cap-cat="' + escapeHtml(c.id) + '"'
        + (on ? ' checked' : '') + '> ' + escapeHtml(c.name) + '</label>';
    }).join('') || '<p style="font-size:12px;color:var(--text-secondary)">No tag categories yet — make one on the Tags screen (e.g. "Products"), then it appears here.</p>';
    const lists = (d.available_lists || []).map(l => {
      const on = (d.lists || []).some(x => x.id === l.id);
      return '<label style="display:block;font-size:13px"><input type="checkbox" data-cap-list="' + escapeHtml(l.id) + '"'
        + (on ? ' checked' : '') + '> ' + escapeHtml(l.name) + '</label>';
    }).join('') || '<p style="font-size:12px;color:var(--text-secondary)">No lists yet.</p>';
    const ph = (d.placeholders || []).map(x => '<code>' + escapeHtml(x.token) + '</code> = ' + escapeHtml(x.means)).join(' · ');
    box.innerHTML =
      '<h4 style="margin:0 0 4px">What a booking does here</h4>'
      + '<p style="font-size:12px;color:var(--text-secondary);margin:0 0 10px">Applied when somebody books, on the held booking (a form fill is a real lead even if they never pay). '
      + ph + '</p>'
      + '<div style="margin-bottom:10px"><strong style="font-size:13px">Tags</strong>'
      + '<div id="bkCapTags">' + tagRows + '</div>'
      + '<button class="btn btn-ghost btn-xs" onclick="bkCapAddTag()">+ Add a tag</button></div>'
      + '<div style="margin-bottom:10px"><strong style="font-size:13px">Tag categories</strong>'
      + '<p style="font-size:12px;color:var(--text-secondary);margin:2px 0 4px">Everyone who books gets every tag in the categories you tick — so a new product tag joins future bookings without touching this screen.</p>'
      + cats + '</div>'
      + '<div style="margin-bottom:10px"><strong style="font-size:13px">Lists</strong>'
      + '<p style="font-size:12px;color:var(--text-secondary);margin:2px 0 4px">The contact joins every list you tick as well as anything a dynamic rule matches.</p>'
      + lists + '</div>'
      + '<button class="btn btn-primary btn-sm" onclick="bkCaptureSave()">Save capture settings</button>';
  } catch (e) {
    box.innerHTML = '<p style="color:var(--text-secondary)">Could not load: ' + escapeHtml(e.message) + '</p>';
  }
};

window.bkCapAddTag = function () {
  const host = document.getElementById('bkCapTags');
  if (!host) return;
  const i = host.querySelectorAll('[data-cap-tag]').length;
  const row = document.createElement('div');
  row.className = 'bk-cap-row';
  row.style.cssText = 'display:flex;gap:6px;margin-bottom:4px';
  row.innerHTML = '<input class="form-input" data-cap-tag="' + i + '" placeholder="e.g. {product} lead" style="flex:1">'
    + '<button class="btn btn-ghost btn-xs" onclick="this.parentNode.remove()">Remove</button>';
  host.appendChild(row);
  row.querySelector('input').focus();
};

window.bkCapDropTag = function (i) {
  const el = document.querySelector('[data-cap-tag="' + i + '"]');
  if (el && el.parentNode) el.parentNode.remove();
};

window.bkCaptureSave = async function () {
  const box = document.getElementById('bkCaptureBox');
  if (!box) return;
  const calendarId = box.dataset.calendar;
  const tags = [];
  box.querySelectorAll('[data-cap-tag]').forEach(el => {
    const v = (el.value || '').trim();
    if (v) tags.push(v);
  });
  const categories = [];
  box.querySelectorAll('[data-cap-cat]').forEach(el => { if (el.checked) categories.push(el.getAttribute('data-cap-cat')); });
  const lists = [];
  box.querySelectorAll('[data-cap-list]').forEach(el => { if (el.checked) lists.push(el.getAttribute('data-cap-list')); });
  try {
    await API.put('/booking/calendars/' + calendarId + '/capture', { tags: tags, categories: categories, lists: lists });
    toast('Saved: ' + tags.length + ' tag(s), ' + categories.length + ' category(ies), ' + lists.length + ' list(s).', 'success');
    bkCaptureOpen(calendarId);
  } catch (e) {
    toast('Could not save: ' + e.message, 'error');
  }
};

// GET /api/bookings/bookings/:id — one booking in full. The list carried enough to cancel, and the
// route that answers "what exactly did they book" had no control, so an operator opening a booking
// had to read the database.
async function bkOpenBooking(id) {
  if (!id) { toast('That booking has no id', 'error'); return; }
  let d = null;
  try { d = await API.get('/bookings/bookings/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not open the booking: ' + ((e && e.message) || e), 'error'); return; }
  const b = (d && (d.booking || d)) || null;
  if (!b) { toast('That booking is gone', 'error'); return; }
  const row = function (label, value) {
    return '<div class="form-group"><label>' + label + '</label><div>' + (value === null || value === undefined || value === '' ? '—' : escapeHtml(String(value))) + '</div></div>';
  };
  showModal('Booking ' + escapeHtml(String(b.business_name || b.contact_name || '')),
    row('Contact', b.contact_name) + row('Email', b.contact_email) + row('Phone', b.contact_phone) +
    row('Calendar', b.calendar_name || b.calendar_slug) + row('Slot', b.slot_name) +
    row('Dates', (b.start_date || '') + ' → ' + (b.end_date || '')) +
    row('Status', b.status) + row('Price paid', (b.price_paid == null ? '' : b.price_paid + ' ' + (b.currency || ''))) +
    row('Booked', b.created_at ? new Date(b.created_at).toLocaleString() : '') +
    (b.notes ? row('Notes', b.notes) : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>');
}

document.addEventListener('click', function (ev) {
  const t = ev.target && ev.target.closest ? ev.target.closest('[data-bk-view]') : null;
  if (!t) return;
  ev.preventDefault();
  bkOpenBooking(t.getAttribute('data-bk-view'));
});


/* ==========================================================================================
 * BOOKING ENGINE console page
 * ------------------------------------------------------------------------------------------
 * One engine, three calendar types. The type is chosen at creation, in plain words, because not
 * every workspace sells newsletter slots. Everything below talks to /api/booking (operator) and
 * shows the /api/public/booking/<slug> link the workspace can hand to customers.
 * ========================================================================================== */

window.BK = { list: [], current: null, detail: null, type: 'appointment' };
window.BK_WS = '';
function bkRemoveEmail(i) { BK.notify.notify_emails.splice(i, 1); bkSaveNotify(); }
function bkRemoveReminder(i) { BK.notify.reminders.splice(i, 1); bkSaveNotify(); }
function bkRemoveTagRule(i) { BK.notify.tag_rules.splice(i, 1); bkSaveNotify(); }
/* EDITING A SAVED RULE: the form is filled with what is stored, and pressing the Add button saves the
 * change to THAT rule instead of appending a second one. Without this, a rule pointing at the wrong
 * list could only be removed and retyped — and nothing on screen showed which rule was wrong. */
function bkEditTagRule(i) {
  var t = (BK.notify.tag_rules || [])[i];
  if (!t) return;
  BK.editingTag = i;
  document.getElementById('bkNewTag').value = t.tag_name || '';
  document.getElementById('bkNewStage').value = t.stage || 'confirm';
  document.getElementById('bkNewMode').value = t.mode || 'add';
  var note = document.getElementById('bkRuleNoteTag');
  if (note) note.innerHTML = 'Editing a saved tag rule — press <b>Add tag rule</b> to save the change. ' +
    '<a href="#" onclick="event.preventDefault();bkCancelRuleEdit(\'tag\')">Cancel</a>';
  bkFlash('Editing a saved tag rule.');
}

function bkEditListRule(i) {
  var l = (BK.notify.list_rules || [])[i];
  if (!l) return;
  BK.editingList = i;
  var sel = document.getElementById('bkNewList');
  if (sel) sel.value = l.list_id || '';
  document.getElementById('bkNewListStage').value = l.stage || 'confirm';
  document.getElementById('bkNewListMode').value = l.mode || 'add';
  var note = document.getElementById('bkRuleNoteList');
  if (note) note.innerHTML = 'Editing a saved list rule — press <b>Add list rule</b> to save the change. ' +
    '<a href="#" onclick="event.preventDefault();bkCancelRuleEdit(\'list\')">Cancel</a>';
  bkFlash('Editing a saved list rule.');
}

function bkCancelRuleEdit(kind) {
  if (kind === 'tag') { BK.editingTag = null; document.getElementById('bkRuleNoteTag').innerHTML = ''; document.getElementById('bkNewTag').value = ''; }
  else { BK.editingList = null; document.getElementById('bkRuleNoteList').innerHTML = ''; }
}
function bkRemoveListRule(i) { BK.notify.list_rules.splice(i, 1); bkSaveNotify(); }

function bkEditSlot(slotId, label, priceCents) {
  showModal('Edit this date',
    '<div class="form-group"><label>Label</label><input type="text" id="bkEdLabel" value="' + escapeHtmlAttr(label || '') + '"></div>' +
    '<div class="form-group"><label>Price (dollars)</label><input type="number" id="bkEdPrice" min="0" step="0.01" value="' + ((priceCents || 0) / 100).toFixed(2) + '"></div>' +
    '<div class="form-group"><label>How many can be sold</label><input type="number" id="bkEdCap" min="0" placeholder="leave empty to keep current"></div>' +
    '<div class="form-group"><label>Availability</label><select id="bkEdStatus"><option value="open">Open — on sale</option><option value="closed">Closed — withdrawn</option></select></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" id="bkEdSave">Save</button>');
  var b = document.getElementById('bkEdSave');
  if (!b) return;
  b.addEventListener('click', async function () {
    var body = {
      label: (document.getElementById('bkEdLabel').value || '').trim() || null,
      price_cents: Math.round((parseFloat(document.getElementById('bkEdPrice').value || '0') || 0) * 100),
      status: document.getElementById('bkEdStatus').value
    };
    var cap = (document.getElementById('bkEdCap').value || '').trim();
    if (cap !== '') body.capacity = parseInt(cap, 10);
    b.disabled = true;
    try {
      await bkCall('PATCH', '/slots/' + encodeURIComponent(slotId), body);
      closeModal(); bkFlash('Date updated.');
      await bkLoadSlotInventory();
    } catch (e) { bkFlash('Could not update the date: ' + ((e && e.message) || e), false); b.disabled = false; }
  });
}

document.addEventListener('click', function (ev) {
  var t = ev.target && ev.target.closest ? ev.target.closest('[data-bkslot-edit]') : null;
  if (!t) return;
  ev.preventDefault();
  bkEditSlot(t.getAttribute('data-bkslot-edit'), t.getAttribute('data-bkslot-label'), parseInt(t.getAttribute('data-bkslot-price'), 10) || 0);
});

// GET /api/booking/orders/:id — one order with its booked positions. The orders table could
// confirm/cancel/mark-paid and never show what was actually booked or what the buyer entered.
//
// WHICH COLUMNS THE SERVER ACTUALLY SENDS (measured 2026-12-05, order f51d9fef): the positions
// carry `starts_at`/`ends_at` (ISO instants) — NOT `start_date`/`start`/`end_date`/`end`. The modal
// read only the second set, so every APPOINTMENT booking showed a blank From/To: the operator could
// open the order and still not see when the appointment is. Date-range calendars (ad slots) do send
// `start_date`/`end_date`, so both shapes are honoured here. A plain `YYYY-MM-DD` is printed as the
// calendar's own date (never fed through `new Date`, which reads it as UTC midnight and can slide a
// day in a negative offset); a timestamp is printed in the reader's own zone WITH that zone named,
// the same rule the booking page and the confirmation mail follow.
//
// WHAT was booked (same measurement): the positions now carry `resource_name`, the position's own
// name from booking_resources (e.g. "Sponsored Post"). Before it was joined in, every POSITION cell
// was blank because the row has no label/product_name/slot_name. The older keys stay in the chain so
// a cached console against an older server still prints whatever it can.
function bkMoment(v) {
  var s = String(v || '');
  if (!s) return '';
  if (!/[T:]/.test(s)) return s;                 // a calendar date, not an instant
  var d = new Date(s);
  if (isNaN(d.getTime())) return s;
  try {
    return d.toLocaleString(undefined, { weekday: 'short', day: '2-digit', month: 'short',
      year: 'numeric', hour: 'numeric', minute: '2-digit', timeZoneName: 'short' });
  } catch (_) { return d.toLocaleString(); }
}

async function bkOpenOrder(id) {
  if (!id) { toast('That order has no id', 'error'); return; }
  let d = null;
  try { d = await bkCall('GET', '/orders/' + encodeURIComponent(id)); }
  catch (e) { toast('Could not open the order: ' + ((e && e.message) || e), 'error'); return; }
  const o = (d && (d.order || d)) || {};
  const bk = (d && (d.bookings || d.positions)) || [];
  const rows = (Array.isArray(bk) ? bk : []).map(function (b) {
    return [escapeHtml(String(b.resource_name || b.label || b.product_name || b.slot_name || '')),
      escapeHtml(bkMoment(b.start_date || b.start || b.starts_at)),
      escapeHtml(bkMoment(b.end_date || b.end || b.ends_at)),
      escapeHtml(String(b.status || ''))];
  });
  const line = function (k, v) { return '<div class="form-group"><label>' + k + '</label><div>' + (v === null || v === undefined || v === '' ? '—' : escapeHtml(String(v))) + '</div></div>'; };
  showModal('Order ' + escapeHtml(String(o.id || '').slice(0, 8)),
    line('Client', o.customer_name) + line('Email', o.customer_email) + line('Phone', o.customer_phone) +
    line('Total', o.total_cents == null ? '' : bkMoney(o.total_cents)) +
    line('Booking', o.status) + line('Payment', o.payment_status) +
    line('Placed', o.created_at ? new Date(o.created_at).toLocaleString() : '') +
    line('Reference', o.reference || o.payment_reference) +
    (rows.length ? dataTable(['Position', 'From', 'To', 'State'], rows, '') : ''),
    '<button class="btn btn-ghost" onclick="closeModal()">Close</button>' +
    '<button class="btn btn-secondary" onclick="bkMarkJobDone(\'' + escapeHtml(String(o.id || '')) + '\')">Mark job done</button>' +
    '<button class="btn btn-secondary" onclick="bkAttendance(\'' + escapeHtml(String(o.id || '')) + '\',\'attended\')">Mark attended</button>' +
    '<button class="btn btn-ghost" onclick="bkAttendance(\'' + escapeHtml(String(o.id || '')) + '\',\'no_show\')">Mark no-show</button>');
}

// MARK JOB DONE on a booking (kanban t_7b2f3629): starts the workspace's JobDone automation (review
// request, its reminder, then the referral request). Pressing it twice changes nothing.
async function bkMarkJobDone(orderId) {
  if (!orderId) return;
  try {
    const r = await API.post('/job-done', { kind: 'booking', id: orderId });
    toast(r.already_done
      ? 'This job was already marked done — nothing was started again.'
      : (r.automations_started > 0
          ? 'Job marked done — the review and referral requests have started.'
          : 'Job marked done.'),
      'success');
    closeModal();
  } catch (e) { toast('Could not mark the job done: ' + ((e && e.message) || e), 'error'); }
}

// Did the booking happen? The app cannot know from a clock, so the operator records it. A no-show
// starts the one re-book follow-up (never the whole reminder ladder again).
async function bkAttendance(orderId, value) {
  if (!orderId) return;
  try {
    await bkCall('POST', '/orders/' + encodeURIComponent(orderId) + '/attendance', { attendance: value });
    toast(value === 'attended' ? 'Marked as attended' : 'Marked as a no-show — the re-book email is queued', 'success');
    closeModal();
  } catch (e) { toast('Could not record attendance: ' + ((e && e.message) || e), 'error'); }
}

document.addEventListener('click', function (ev) {
  const t = ev.target && ev.target.closest ? ev.target.closest('[data-bkord-open]') : null;
  if (!t) return;
  ev.preventDefault();
  bkOpenOrder(t.getAttribute('data-bkord-open'));
});