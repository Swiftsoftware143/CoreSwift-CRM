/* CoreSwift console module: global search
 *
 * The tenant console had NO data search: the sidebar box finds SCREENS, and every list tab has its
 * own filter, but nothing searched contacts, companies and deals together. The route for exactly
 * that has existed all along — GET /api/dashboard/search/query (tenant-scoped, top 10 per type,
 * documented in the user guide) — with no screen calling it, which is the defect this module fixes.
 *
 * Behaviour:
 *  - the header box (#globalSearch) queries once the term reaches 2 characters, 220 ms after the
 *    last keystroke, and a stale answer can never overwrite a newer one (sequence guard);
 *  - results are grouped Contacts / Companies / Deals; clicking one opens its own editor
 *    (editContact / editCompany / plOpenDeal) after switching to the owning tab;
 *  - Ctrl/Cmd+K focuses the box, Arrow keys move, Enter opens, Escape closes;
 *  - a failed read says the search could not run — it never claims "no matches", which would be a
 *    lie about a request that never answered.
 */
var GS_TIMER = null;
var GS_SEQ = 0;
var GS_ITEMS = [];
var GS_ACTIVE = -1;
var GS_LAST_Q = '';

function gsById(id) { return document.getElementById(id); }

function gsEsc(value) {
  return String(value == null ? '' : value).replace(/[&<>"']/g, function (ch) {
    return ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[ch];
  });
}

function gsInit() {
  var input = gsById('globalSearch');
  if (!input || input.getAttribute('data-gs-bound') === '1') return;
  input.setAttribute('data-gs-bound', '1');
  input.addEventListener('input', function () { gsSchedule(this.value); });
  input.addEventListener('keydown', gsKey);
  document.addEventListener('keydown', function (e) {
    if ((e.ctrlKey || e.metaKey) && String(e.key).toLowerCase() === 'k') {
      e.preventDefault();
      input.focus();
      if (input.select) input.select();
    }
  });
  document.addEventListener('click', function (e) {
    var t = e.target;
    if (!t || !t.closest || !t.closest('.gsearch')) gsClose();
  });
  var box = gsById('gsearchResults');
  if (box) {
    box.addEventListener('click', function (e) {
      var add = e.target && e.target.closest ? e.target.closest('[data-gs-add]') : null;
      if (add) {
        e.preventDefault();
        gsAddContact(GS_LAST_Q);
        return;
      }
      var btn = e.target && e.target.closest ? e.target.closest('[data-gs-kind]') : null;
      if (btn) {
        e.preventDefault();
        gsOpen(btn.getAttribute('data-gs-kind'), btn.getAttribute('data-gs-id'));
      }
    });
  }
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', gsInit);
else gsInit();

function gsSchedule(raw) {
  clearTimeout(GS_TIMER);
  var q = String(raw == null ? '' : raw).trim();
  if (q.length < 2) {
    gsPaintMessage(q.length ? 'Keep typing — two characters is the minimum.' : 'Search your contacts, companies and deals.');
    return;
  }
  GS_TIMER = setTimeout(function () { gsRun(q); }, 220);
}

async function gsRun(q) {
  GS_LAST_Q = q;
  var seq = ++GS_SEQ;
  try {
    var d = await API.get('/dashboard/search/query?q=' + encodeURIComponent(q));
    if (seq !== GS_SEQ) return;
    gsPaint(q, d || {});
  } catch (e) {
    if (seq !== GS_SEQ) return;
    gsPaintMessage('Search could not run just now — ' + ((e && e.message) || 'please try again in a moment.'));
  }
}

function gsPaintMessage(text) {
  GS_ITEMS = [];
  GS_ACTIVE = -1;
  var box = gsById('gsearchResults');
  var input = gsById('globalSearch');
  if (!box) return;
  box.innerHTML = '<div class="gsearch-empty">' + gsEsc(text) + '</div>';
  box.classList.add('open');
  if (input) input.setAttribute('aria-expanded', 'true');
}

function gsPaint(q, d) {
  var contacts = d.contacts || [];
  var companies = d.companies || [];
  var deals = d.opportunities || [];
  GS_ITEMS = [];
  GS_ACTIVE = -1;
  var html = '';
  function group(title, rows, kind, label, sub) {
    if (!rows.length) return;
    html += '<div class="gsearch-group">' + gsEsc(title) + '</div>';
    rows.forEach(function (r) {
      var id = String(r.id || '');
      GS_ITEMS.push({ kind: kind, id: id });
      html += '<button type="button" class="gsearch-item" role="option" data-ops="global-search-result"' +
        ' data-gs-kind="' + gsEsc(kind) + '" data-gs-id="' + gsEsc(id) + '">' +
        gsEsc(label(r) || '—') +
        (sub(r) ? '<small>' + gsEsc(sub(r)) + '</small>' : '') +
        '</button>';
    });
  }
  group('Contacts', contacts, 'contact',
    function (c) { return ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.phone; },
    function (c) { return [c.email, c.phone].filter(Boolean).join(' · '); });
  group('Companies', companies, 'company',
    function (c) { return c.name; },
    function (c) { return c.email || ''; });
  group('Deals', deals, 'deal',
    function (o) { return o.name; },
    function (o) { return o.is_won ? 'won' : 'open'; });

  var box = gsById('gsearchResults');
  var input = gsById('globalSearch');
  if (!box) return;
  if (!GS_ITEMS.length) {
    gsPaintNoMatch(q);
    return;
  }
  box.innerHTML = html;
  box.classList.add('open');
  if (input) input.setAttribute('aria-expanded', 'true');
}

function gsPaintNoMatch(q) {
  GS_ITEMS = [];
  GS_ACTIVE = -1;
  var box = gsById('gsearchResults');
  var input = gsById('globalSearch');
  if (!box) return;
  box.innerHTML =
    '<div class="gsearch-empty">Nothing matches “' + gsEsc(q) + '” in contacts, companies or deals.</div>' +
    '<button type="button" class="gsearch-item" data-ops="global-search-add" data-gs-add="1">➕ Add “' +
    gsEsc(q) + '” as a contact</button>';
  box.classList.add('open');
  if (input) input.setAttribute('aria-expanded', 'true');
}

function gsSetValue(id, value) {
  var el = gsById(id);
  if (el) el.value = value;
}

/* A name that matches nothing is usually a person the operator has not added yet: open the new-contact
 * form, pre-filled, instead of dead-ending the search. Nothing is created until Save is pressed. */
function gsAddContact(term) {
  var q = String(term == null ? '' : term).trim().replace(/^[“"]|[”"]$/g, '');
  if (!q) return;
  gsClose();
  switchTab('contacts');
  if (typeof showAddContactModal !== 'function') return;
  showAddContactModal();
  var isEmail = /^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(q);
  if (isEmail) {
    gsSetValue('ctAddEmail', q);
  } else {
    var parts = q.split(/\s+/);
    if (parts.length === 1) {
      gsSetValue('ctAddFirst', parts[0]);
    } else {
      gsSetValue('ctAddFirst', parts.slice(0, -1).join(' '));
      gsSetValue('ctAddLast', parts[parts.length - 1]);
    }
  }
  var focusEl = gsById(isEmail || !gsById('ctAddLast') ? 'ctAddFirst' : 'ctAddLast');
  if (focusEl && focusEl.focus) focusEl.focus();
  if (typeof toast === 'function') toast('Filled in from your search — press Save to create the contact', 'info');
}

function gsKey(e) {
  var box = gsById('gsearchResults');
  if (e.key === 'Escape') {
    e.preventDefault();
    gsClose();
    if (this && this.blur) this.blur();
    return;
  }
  if (!box || !box.classList.contains('open') || !GS_ITEMS.length) {
    if (e.key === 'Enter') e.preventDefault();
    return;
  }
  var items = box.querySelectorAll('.gsearch-item');
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    var step = e.key === 'ArrowDown' ? 1 : -1;
    GS_ACTIVE = (GS_ACTIVE + step + items.length) % items.length;
    for (var i = 0; i < items.length; i++) items[i].classList.toggle('active', i === GS_ACTIVE);
    if (items[GS_ACTIVE] && items[GS_ACTIVE].scrollIntoView) items[GS_ACTIVE].scrollIntoView({ block: 'nearest' });
    return;
  }
  if (e.key === 'Enter') {
    e.preventDefault();
    var pick = GS_ITEMS[GS_ACTIVE >= 0 ? GS_ACTIVE : 0];
    if (pick) gsOpen(pick.kind, pick.id);
  }
}

function gsOpen(kind, id) {
  if (!id) return;
  if (kind === 'contact') {
    switchTab('contacts');
    if (typeof editContact === 'function') editContact(id);
  } else if (kind === 'company') {
    switchTab('companies');
    if (typeof editCompany === 'function') editCompany(id);
  } else if (kind === 'deal') {
    switchTab('pipelines');
    if (typeof plOpenDeal === 'function') plOpenDeal(id);
  }
  gsClose();
}

function gsClose() {
  clearTimeout(GS_TIMER);
  GS_SEQ++;
  var box = gsById('gsearchResults');
  var input = gsById('globalSearch');
  if (box) {
    box.classList.remove('open');
    box.innerHTML = '';
  }
  if (input) input.setAttribute('aria-expanded', 'false');
}
