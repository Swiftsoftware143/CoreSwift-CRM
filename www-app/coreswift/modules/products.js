/* CoreSwift console module: products
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// This panel needs a tab of its OWN (kanban t_5e47191a). `TAB_RENDERERS['inbox']` above is claimed
// TWICE: this inline script registers inboxShell, then private-email-inbox.js (loaded after it) does
// `TAB_RENDERERS['inbox'] = window.renderPeInbox` and wins. Measured in Chromium 2026-11-11: opening
// Shared Inbox renders the mail client, so the domains/mailboxes/auto-replies/send panel had NO
// reachable route — every control in it (catch-all, provider credential, inbound signing key,
// Add domain) was dead on arrival. Registering the same panel under its own id gives it a menu entry
// that cannot be taken over, without touching the mail client's file.

// ── PRODUCTS & LIFETIME VALUE (kanban C8) ────────────────────────────────────────────────────────────
// Everything here is doable in the account: a catalogue you can add to, a purchase you can record
// against a person, and the lifetime value the app computes from those records.
// The catalogue as last read, so an Edit can fill the form without another round-trip, and the id
// being edited (null = the form is in "add" mode). Both are top-level so the minified twin keeps them.
let pvLastRows = [];
let pvEditing = null;

// ── PURCHASES BOUGHT THROUGH ANOTHER APP (kanban t_c3f1344f) ────────────────────────────────
// A connected app (the directory) sends purchases into this account's ledger keyed by the seller's
// (source_app, source_sku). This workspace's own product is resolved by the admin-editable map below;
// a row the map cannot resolve stays in the "waiting to be mapped" list until someone maps it, and the
// write then backfills those rows in place. Nothing is hard-wired: the product for each code is a choice.
let pvMappings = [];
let pvUnmapped = [];
let pvMappingEditing = null;

function pvIntervalLabel(iv) {
  return { one_off: 'Once', monthly: 'Monthly', quarterly: 'Quarterly', yearly: 'Yearly' }[iv] || (iv || '—');
}

function productsShell() {
  return '<h2>Products &amp; Lifetime Value</h2>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">What you sell</h3>' +
      '<div id="pvProducts"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
      '<div class="bk-form" style="margin-top:12px">' +
        '<label>Name<input id="pvName" placeholder="Starter Package"></label>' +
        '<label>Price ($)<input id="pvPrice" type="number" min="0" step="0.01" placeholder="0.00"><span class="muted" style="font-weight:400">Dollars and cents — type 135 for $135.00. Leave blank to save a service with no price yet (shown as “No price set”).</span></label>' +
        '<label>Charged<select id="pvInterval"><option value="one_off">Once</option><option value="monthly">Monthly</option><option value="quarterly">Quarterly</option><option value="yearly">Yearly</option></select></label>' +
        '<button class="btn btn-primary btn-sm" id="pvSaveBtn" onclick="pvAddProduct()">Add product</button>' +
        '<button class="btn btn-secondary btn-sm" id="pvCancelBtn" style="display:none" onclick="pvCancelEdit()">Cancel</button>' +
      '</div><div id="pvMsg" style="margin-top:6px"></div>' +
    '</div>' +
    '<div class="card"><h3 style="margin-top:0">What one client has spent</h3>' +
      '<p class="muted" style="margin-top:0">Enter the contact&rsquo;s email. The value is worked out from their purchases: paid one-offs once, recurring ones by the periods elapsed, refunds and unpaid shown separately.</p>' +
      '<div class="bk-form">' +
        '<label>Contact email<input id="pvContact" placeholder="client@example.com"></label>' +
        '<button class="btn btn-secondary btn-sm" onclick="pvLoadContact()">Look up</button>' +
      '</div>' +
      '<div id="pvContactOut" style="margin-top:12px"></div>' +
    '</div>' +
    '<div class="card" style="margin-top:18px"><h3 style="margin-top:0">Purchases bought through another app</h3>' +
      '<p class="muted" style="margin-top:0">Purchases that arrive from a connected app (for example the directory) are matched to one of your own products by the seller&rsquo;s product code (SKU). You choose which product each code maps to here &mdash; nothing is hard-wired.</p>' +
      '<div id="pvMappings"></div>' +
      '<div id="pvMappingForm" style="margin-top:12px"></div>' +
      '<div id="pvMappingMsg" style="margin-top:6px"></div>' +
    '</div>';
}

async function pvAddProduct() {
  const name = (document.getElementById('pvName').value || '').trim();
  const rawPrice = (document.getElementById('pvPrice').value || '').trim();
  // A blank price is a service with NO price yet (an industry-pack service): saved with
  // price_set=false, never as an invented $0.00.
  const priced = rawPrice !== '';
  const price = Math.round((parseFloat(rawPrice) || 0) * 100);
  const interval = document.getElementById('pvInterval').value;
  const msg = document.getElementById('pvMsg');
  if (!name) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">A product needs a name.</span>'; return; }
  const editing = pvEditing;
  try {
    // ONE form, two actions: without an id it adds, with one it CHANGES the catalogue row in place
    // (name, price, charge interval) instead of forcing a retire-and-re-add — which used to be the
    // only way to correct a price, and left the old row retired with a misleading retired entry.
    if (editing) {
      const body = { name: name, interval: interval, price_set: priced };
      if (priced) body.price_cents = price;
      await API.patch('/products/' + encodeURIComponent(editing), body);
      if (msg) msg.innerHTML = '<span style="color:var(--success)">Saved &ldquo;' + escapeHtml(name) + '&rdquo;.</span>';
      pvCancelEdit();
    } else {
      const body = { name: name, interval: interval, price_set: priced };
      if (priced) body.price_cents = price;
      await API.post('/products', body);
      if (msg) msg.innerHTML = '<span style="color:var(--success)">Product added.</span>';
      document.getElementById('pvName').value = '';
      document.getElementById('pvPrice').value = '';
    }
    pvLoadProducts();
  } catch (e) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>'; }
}

// Fill the ONE form with the row's current values and switch it to "save" mode. The id comes from the
// catalogue row, never from free text, so the PATCH can only address a product this account just listed.
function pvEditProduct(id) {
  const r = (pvLastRows || []).filter(function (x) { return String(x.id) === String(id); })[0];
  if (!r) return;
  pvEditing = r.id;
  const n = document.getElementById('pvName'), p = document.getElementById('pvPrice'), i = document.getElementById('pvInterval');
  if (n) n.value = r.name || '';
  if (p) p.value = r.price_set === false ? '' : (Number(r.price_cents || 0) / 100).toFixed(2);
  if (i) i.value = r.interval || 'one_off';
  const btn = document.getElementById('pvSaveBtn'), cx = document.getElementById('pvCancelBtn'), msg = document.getElementById('pvMsg');
  if (btn) btn.textContent = 'Save changes';
  if (cx) cx.style.display = '';
  if (msg) msg.innerHTML = '<span class="muted">Editing &ldquo;' + escapeHtml(r.name) + '&rdquo; — change the fields below, then Save changes.</span>';
  if (n && n.scrollIntoView) n.scrollIntoView({ block: 'center', behavior: 'smooth' });
  if (n && n.focus) n.focus();
}

function pvCancelEdit() {
  pvEditing = null;
  const n = document.getElementById('pvName'), p = document.getElementById('pvPrice'), i = document.getElementById('pvInterval');
  if (n) n.value = '';
  if (p) p.value = '';
  if (i) i.value = 'one_off';
  const btn = document.getElementById('pvSaveBtn'), cx = document.getElementById('pvCancelBtn');
  if (btn) btn.textContent = 'Add product';
  if (cx) cx.style.display = 'none';
}

async function pvRetireProduct(id) {
  if (!confirmThen('Retire this product? It is marked retired in the catalogue - it can no longer be picked for a new sale, and purchases already recorded keep their name and value. You can put it back with Reactivate.')) return;
  try { await API.del('/products/' + encodeURIComponent(id)); if (pvEditing === id) pvCancelEdit(); pvLoadProducts(); }
  catch (e) { window.alert('Could not retire it: ' + (e.message || e)); }
}

// Retiring was ONE-WAY from the console: the DELETE marks the row inactive and the only control on an
// inactive row disappeared, while PATCH /api/products/<id> could already set is_active back. A product
// retired by mistake left the operator re-adding it under a second name.
async function pvReactivateProduct(id) {
  try {
    const r = (pvLastRows || []).filter(function (x) { return String(x.id) === String(id); })[0] || {};
    await API.patch('/products/' + encodeURIComponent(id), { name: r.name || 'Product', is_active: true });
    pvLoadProducts();
  } catch (e) { window.alert('Could not put it back: ' + (e.message || e)); }
}

async function pvLoadProducts() {
  const el = document.getElementById('pvProducts');
  if (!el) return;
  let rows = [], err = '';
  try { const d = await API.get('/products'); rows = (d && d.products) || []; }
  catch (e) { err = e.message || String(e); }
  if (err) { el.innerHTML = '<p style="color:var(--danger)">' + escapeHtml(err) + '</p>'; return; }
  pvLastRows = rows;
  if (!rows.length) { el.innerHTML = '<p class="muted" style="margin:0">Nothing in the catalogue yet. Add your first product below — until then a purchase can still be recorded as a one-off.</p>'; return; }
  el.innerHTML = '<table class="table"><thead><tr><th>Product</th><th>Price</th><th>Charged</th><th></th></tr></thead><tbody>' +
    rows.map(function (r) {
      const label = { one_off: 'Once', monthly: 'Monthly', quarterly: 'Quarterly', yearly: 'Yearly' }[r.interval] || r.interval;
      const idAttr = escapeHtmlAttr(r.id);
      return '<tr><td>' + escapeHtml(r.name) + (r.is_active ? '' : ' <span class="badge">retired</span>') + '</td>' +
        '<td>' + (r.price_set === false ? '<span class="muted" title="This service has no price yet — edit it to add your own.">No price set</span>' : bkMoney(r.price_cents)) + '</td><td>' + escapeHtml(label) + '</td>' +
        '<td style="text-align:right;white-space:nowrap">' +
          '<button class="btn btn-secondary btn-sm" onclick="pvEditProduct(\'' + idAttr + '\')">Edit</button> ' +
          (r.is_active
            ? '<button class="btn btn-secondary btn-sm" onclick="pvRetireProduct(\'' + idAttr + '\')">Retire</button>'
            : '<button class="btn btn-primary btn-sm" onclick="pvReactivateProduct(\'' + idAttr + '\')">Reactivate</button>') +
        '</td></tr>';
    }).join('') + '</tbody></table>';
}

async function pvLoadContact() {
  const email = (document.getElementById('pvContact').value || '').trim();
  const out = document.getElementById('pvContactOut');
  if (!email) { if (out) out.innerHTML = '<p class="muted">Enter an email first.</p>'; return; }
  out.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Looking up…</div>';
  try {
    const c = await API.get('/contacts?search=' + encodeURIComponent(email) + '&limit=1');
    const list = (c && (c.contacts || c.items)) || (Array.isArray(c) ? c : []);
    const hit = list[0];
    if (!hit) { out.innerHTML = '<p class="muted">No contact with that email in this account.</p>'; return; }
    const ltv = await API.get('/contacts/' + encodeURIComponent(hit.id) + '/lifetime-value');
    const purchases = await API.get('/contacts/' + encodeURIComponent(hit.id) + '/purchases');
    const rows = (purchases && purchases.purchases) || [];
    out.innerHTML = '<h4 style="margin:0 0 6px">' + escapeHtml((hit.first_name || '') + ' ' + (hit.last_name || '')).trim() + ' — ' + bkMoney(ltv.total_cents) + '</h4>' +
      '<p style="margin:0 0 8px"><strong>Made of:</strong> ' + bkMoney(ltv.one_off_cents) + ' one-off + ' + bkMoney(ltv.recurring_cents) + ' recurring.' +
      (ltv.refunded_cents ? ' <span class="muted">Refunded separately: ' + bkMoney(ltv.refunded_cents) + '.</span>' : '') +
      (ltv.unpaid_cents ? ' <span class="muted">Unpaid separately: ' + bkMoney(ltv.unpaid_cents) + '.</span>' : '') + '</p>' +
      // ── THE GAP IS SAID NEXT TO THE FIGURE (kanban t_939b2e68) ─────────────────────────────────
      // A lifetime number is computed from this contact's purchases, and only a sale with a person on
      // it becomes a purchase. So sales recorded without a contact are invisible in the total: the
      // caption comes from the server and says how many, instead of this screen presenting a clean
      // number over a gap. An empty caption is the only honest "there is nothing missing".
      (ltv.unlinked_sales_caption ? '<p style="margin:0 0 8px;color:var(--warning);font-weight:500">' + escapeHtml(ltv.unlinked_sales_caption) + '</p>' : '') +
      (ltv.orders_without_contact ? '<p class="muted" style="margin:0 0 8px">' + ltv.orders_without_contact + ' booking' + (ltv.orders_without_contact === 1 ? '' : 's') + ' on this account name nobody at all — marking one paid will ask you who the client was.</p>' : '') +
      // ── A SALE CAN BE CORRECTED (2026-12-06) ───────────────────────────────────────────────────
      // The ledger used to be append-only: refunds and mistyped amounts were permanent, so the
      // lifetime figure above could never be made right. Each row now carries the two corrections a
      // record actually needs — flip paid↔refunded, or remove a sale filed against the wrong person.
      (rows.length ? '<table class="table"><thead><tr><th>Product</th><th>Amount</th><th>State</th><th></th></tr></thead><tbody>' +
        rows.map(function (r) {
          const cid = escapeHtmlAttr(hit.id), rid = escapeHtmlAttr(r.id);
          const flip = r.status === 'refunded'
            ? '<button class="btn btn-secondary btn-sm" onclick="pvSetPurchase(\'' + cid + '\',\'' + rid + '\',\'paid\')">Mark paid</button>'
            : '<button class="btn btn-secondary btn-sm" onclick="pvSetPurchase(\'' + cid + '\',\'' + rid + '\',\'refunded\')">Refund</button>';
          return '<tr><td>' + escapeHtml(r.product_name) + '</td><td>' + bkMoney(r.amount_cents) + '</td><td>' + escapeHtml(r.status) + '</td>' +
            '<td style="text-align:right;white-space:nowrap">' + flip + ' ' +
            '<button class="btn btn-secondary btn-sm" onclick="pvDeletePurchase(\'' + cid + '\',\'' + rid + '\')">Remove</button></td></tr>';
        }).join('') +
        '</tbody></table>' : '<p class="muted">No purchases recorded for this contact yet.</p>') +
      '<div class="bk-form" style="margin-top:10px">' +
        '<label>Amount ($)<input id="pvAmt" type="number" min="0" step="0.01" value="0.00"></label>' +
        '<label>Product name<input id="pvProdName" placeholder="what they bought"></label>' +
        '<label>State<select id="pvState"><option value="paid">Paid</option><option value="unpaid">Unpaid</option><option value="refunded">Refunded</option></select></label>' +
        '<button class="btn btn-primary btn-sm" onclick="pvAddPurchase(\'' + escapeHtmlAttr(hit.id) + '\')">Record purchase</button>' +
      '</div>';
  } catch (e) { out.innerHTML = '<p style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</p>'; }
}

async function pvAddPurchase(contactId) {
  const amount = Math.round((parseFloat(document.getElementById('pvAmt').value) || 0) * 100);
  const name = (document.getElementById('pvProdName').value || '').trim();
  const status = document.getElementById('pvState').value;
  try {
    await API.post('/contacts/' + encodeURIComponent(contactId) + '/purchases', { product_name: name || 'One-off sale', amount_cents: amount, status: status });
    pvLoadContact();
  } catch (e) { window.alert('Could not record it: ' + (e.message || e)); }
}

// Flip one recorded sale between paid and refunded. The lifetime figure excludes refunds, so this is
// what makes the number above correctable after money goes back to the customer.
async function pvSetPurchase(contactId, purchaseId, status) {
  try {
    await API.patch('/contacts/' + encodeURIComponent(contactId) + '/purchases/' + encodeURIComponent(purchaseId), { status: status });
    pvLoadContact();
  } catch (e) { window.alert('Could not change it: ' + (e.message || e)); }
}

// Remove a sale filed against the wrong person or by mistake. The audit log keeps what was removed.
async function pvDeletePurchase(contactId, purchaseId) {
  if (!confirmThen('Remove this sale from the ledger? The lifetime figure will be recalculated without it, and the audit log keeps a record of what was removed.')) return;
  try {
    await API.del('/contacts/' + encodeURIComponent(contactId) + '/purchases/' + encodeURIComponent(purchaseId));
    pvLoadContact();
  } catch (e) { window.alert('Could not remove it: ' + (e.message || e)); }
}

// ── PURCHASES BOUGHT THROUGH ANOTHER APP: the admin-editable SKU→product map ──────────────────
// GET /api/products/mappings answers { mappings: [...], unmapped: [...] }. mappings rows are joined
// to the workspace's product (product_name, product_interval, product_price_cents); unmapped rows are
// ledger rows that matched no map, with the seller's own label and a purchase count. The ONE add/edit
// form below is reused for "Map to…" (pre-filled) and "Change product" (edit mode) — nothing duplicated.

function pvProductOptions(selectedId) {
  const products = (pvLastRows || []).filter(function (p) { return p.is_active !== false; });
  if (!products.length) return '<option value="">Add a product above first</option>';
  return products.map(function (p) {
    const sel = String(p.id) === String(selectedId) ? ' selected' : '';
    return '<option value="' + escapeHtmlAttr(p.id) + '"' + sel + '>' +
      escapeHtml(p.name + ' — ' + bkMoney(p.price_cents) + ' ' + pvIntervalLabel(p.interval)) + '</option>';
  }).join('');
}

function pvRenderMappingForm() {
  const el = document.getElementById('pvMappingForm');
  if (!el) return;
  const editing = pvMappingEditing;
  const cur = editing ? (pvMappings.filter(function (m) { return String(m.id) === String(editing); })[0] || {}) : {};
  const products = (pvLastRows || []).filter(function (p) { return p.is_active !== false; });
  const noCatalogue = !products.length;
  el.innerHTML =
    '<div class="bk-form">' +
      '<label>Source app<input id="pvMapApp" placeholder="directory" value="' + escapeHtmlAttr(cur.source_app || '') + '"></label>' +
      '<label>Seller code (SKU)<input id="pvMapSku" placeholder="the seller\'s product code" value="' + escapeHtmlAttr(cur.source_sku || '') + '"></label>' +
      '<label>Billing period<select id="pvMapInterval">' +
        '<option value=""' + (!cur.interval ? ' selected' : '') + '>Any period</option>' +
        '<option value="monthly"' + (cur.interval === 'monthly' ? ' selected' : '') + '>Monthly</option>' +
        '<option value="quarterly"' + (cur.interval === 'quarterly' ? ' selected' : '') + '>Quarterly</option>' +
        '<option value="yearly"' + (cur.interval === 'yearly' ? ' selected' : '') + '>Yearly</option>' +
        '<option value="one_off"' + (cur.interval === 'one_off' ? ' selected' : '') + '>Once</option>' +
      '</select><span class="muted" style="font-weight:400">Pick a period only when the same code is sold at two prices (monthly and yearly) — otherwise leave it on Any period.</span></label>' +
      '<label>Your product<select id="pvMapProduct"' + (noCatalogue ? ' disabled' : '') + '>' + pvProductOptions(cur.product_id) + '</select></label>' +
      '<button class="btn btn-primary btn-sm" id="pvMapSaveBtn" onclick="pvSaveMapping()"' + (noCatalogue ? ' disabled' : '') + '>' + (editing ? 'Save changes' : 'Save mapping') + '</button>' +
      (editing ? '<button class="btn btn-secondary btn-sm" id="pvMapCancelBtn" onclick="pvCancelMappingEdit()">Cancel</button>' : '') +
    '</div>' +
    (noCatalogue ? '<p class="muted" style="margin:6px 0 0">Add a product above first, then map its codes here.</p>' : '');
}

function pvRenderMappings() {
  const el = document.getElementById('pvMappings');
  if (!el) return;
  let h = '';
  if (pvMappings.length) {
    h += '<table class="table"><thead><tr><th>Source app</th><th>Seller code (SKU)</th><th>Period</th><th>Your product</th><th></th></tr></thead><tbody>' +
      pvMappings.map(function (m) {
        return '<tr><td>' + escapeHtml(m.source_app || '—') + '</td><td><code>' + escapeHtml(m.source_sku || '—') + '</code></td>' +
          '<td>' + (m.interval ? escapeHtml(pvIntervalLabel(m.interval)) : '<span class="muted">Any</span>') + '</td>' +
          '<td>' + escapeHtml(m.product_name || '—') + ' <span class="muted">(' + bkMoney(m.product_price_cents) + ' ' + escapeHtml(pvIntervalLabel(m.product_interval)) + ')</span></td>' +
          '<td style="text-align:right;white-space:nowrap">' +
            '<button class="btn btn-secondary btn-sm" onclick="pvChangeMapping(\'' + escapeHtmlAttr(m.id) + '\')">Change product</button> ' +
            '<button class="btn btn-secondary btn-sm" onclick="pvRemoveMapping(\'' + escapeHtmlAttr(m.id) + '\')">Remove</button>' +
          '</td></tr>';
      }).join('') + '</tbody></table>';
  } else {
    h += '<p class="muted" style="margin:0 0 12px">No mappings yet. Map a seller&rsquo;s code below so its purchases land on the right product.</p>';
  }
  if (pvUnmapped.length) {
    h += '<h4 style="margin:14px 0 6px">Waiting to be mapped</h4>' +
      '<table class="table"><thead><tr><th>Source app</th><th>Seller code</th><th>Period</th><th>What the seller called it</th><th>Purchases</th><th>First seen</th><th>Last seen</th><th></th></tr></thead><tbody>' +
      pvUnmapped.map(function (u, i) {
        return '<tr><td>' + escapeHtml(u.source_app || '—') + '</td><td><code>' + escapeHtml(u.source_sku || '—') + '</code></td>' +
          '<td>' + (u.interval ? escapeHtml(pvIntervalLabel(u.interval)) : '—') + '</td>' +
          '<td>' + escapeHtml(u.product_label || '—') + '</td>' +
          '<td>' + String(u.purchases || 0) + '</td>' +
          '<td>' + (u.first_at ? new Date(u.first_at).toLocaleDateString() : '—') + '</td>' +
          '<td>' + (u.last_at ? new Date(u.last_at).toLocaleDateString() : '—') + '</td>' +
          '<td style="text-align:right;white-space:nowrap"><button class="btn btn-primary btn-sm" onclick="pvMapSku(' + i + ')">Map to&hellip;</button></td></tr>';
      }).join('') + '</tbody></table>';
  }
  el.innerHTML = h;
}

async function pvLoadMappings() {
  const el = document.getElementById('pvMappings');
  if (!el) return;
  try {
    const d = await API.get('/products/mappings');
    pvMappings = (d && Array.isArray(d.mappings)) ? d.mappings : [];
    pvUnmapped = (d && Array.isArray(d.unmapped)) ? d.unmapped : [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  pvRenderMappings();
  pvRenderMappingForm();
}

// "Map to…" from the waiting list: switch the ONE form to add mode and pre-fill the seller's key.
function pvMapSku(idx) {
  const u = pvUnmapped[idx] || {};
  pvMappingEditing = null;
  pvRenderMappingForm();
  const a = document.getElementById('pvMapApp'), s = document.getElementById('pvMapSku'), iv = document.getElementById('pvMapInterval');
  if (a) a.value = u.source_app || '';
  if (s) s.value = u.source_sku || '';
  if (iv) iv.value = u.interval || '';
  const p = document.getElementById('pvMapProduct');
  if (p) p.focus();
}

// "Change product" on an existing mapping: the same form in edit mode, pre-filled with the row.
function pvChangeMapping(id) {
  pvMappingEditing = id;
  pvRenderMappingForm();
  const p = document.getElementById('pvMapProduct');
  if (p) p.focus();
}

function pvCancelMappingEdit() {
  pvMappingEditing = null;
  pvRenderMappingForm();
}

async function pvSaveMapping() {
  const app = (document.getElementById('pvMapApp').value || '').trim();
  const sku = (document.getElementById('pvMapSku').value || '').trim();
  const periodEl = document.getElementById('pvMapInterval');
  const period = periodEl ? periodEl.value : '';
  const product = document.getElementById('pvMapProduct').value;
  const msg = document.getElementById('pvMappingMsg');
  const fail = function (m) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(m) + '</span>'; };
  if (!app) { fail('Name the source app (for example &ldquo;directory&rdquo;).'); return; }
  if (!sku) { fail('Name the seller&rsquo;s product code (SKU).'); return; }
  if (!product) { fail('Pick one of your products &mdash; add one above first if the catalogue is empty.'); return; }
  const body = { source_app: app, source_sku: sku, interval: period, product_id: product };
  try {
    let backfilled = 0;
    if (pvMappingEditing) {
      const d = await API.patch('/products/mappings/' + encodeURIComponent(pvMappingEditing), body);
      backfilled = d && d.backfilled;
    } else {
      const d = await API.post('/products/mappings', body);
      backfilled = d && d.backfilled;
    }
    pvMappingEditing = null;
    if (msg) msg.innerHTML = '<span style="color:var(--success)">Saved' + (backfilled > 0 ? ' &mdash; now linked ' + backfilled + ' existing purchase' + (backfilled === 1 ? '' : 's') : '') + '.</span>';
    pvLoadMappings();
  } catch (e) { fail(e.message || String(e)); }
}

async function pvRemoveMapping(id) {
  const m = pvMappings.filter(function (x) { return String(x.id) === String(id); })[0] || {};
  if (!confirmThen('Remove the mapping from ' + (m.source_app || 'this app') + ' code ' + (m.source_sku || '') + '? Purchases that arrive under that code go back to &ldquo;waiting to be mapped&rdquo;.')) return;
  try {
    await API.del('/products/mappings/' + encodeURIComponent(id));
    if (pvMappingEditing === id) pvMappingEditing = null;
    pvLoadMappings();
  } catch (e) {
    const msg = document.getElementById('pvMappingMsg');
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

TAB_RENDERERS['products'] = productsShell;
TAB_LOADERS['products'] = async function () { await pvLoadProducts(); pvLoadMappings(); };