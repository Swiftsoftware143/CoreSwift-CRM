/* CoreSwift console module: quotes (kanban t_6adfc57b, Card 4)
 * Quotes — a product and service list (name, description, price), quote records linked to a
 * contact and deal with line items, quantity, discount, tax, total, notes, terms and expiry
 * (14 days by default), the branded customer page the customer opens on their phone (Accept,
 * Decline, Ask a question), the statuses (Draft, Sent, Viewed, Accepted, Declined, Expired) and
 * the PDF. Money is whole cents and the server calculates every total; the tax rate is what the
 * user typed and is never guessed. A sent quote is locked — an edit creates a new version and the
 * old customer link shows the newest version.
 */

const Q_STATE = { quotes: [], products: [], contacts: [], deals: [], detail: null, editingProduct: null,
  form: null, productMsg: '' };

const Q_STATUSES = ['draft', 'sent', 'viewed', 'accepted', 'declined', 'expired'];

function qStatusLabel(s) {
  return { draft: 'Draft', sent: 'Sent', viewed: 'Viewed', accepted: 'Accepted', declined: 'Declined', expired: 'Expired' }[s] || s;
}

function qStatusBadge(s) {
  const cls = s === 'accepted' ? 'badge-success' : (s === 'declined' || s === 'expired') ? 'badge-error'
    : s === 'viewed' ? 'badge-primary' : s === 'sent' ? 'badge-warning' : 'badge-muted';
  return '<span class="badge ' + cls + '">' + escapeHtml(qStatusLabel(s)) + '</span>';
}

function qMoney(cents, currency) {
  const neg = cents < 0;
  const abs = Math.abs(cents || 0);
  const whole = String(Math.floor(abs / 100)).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
  const frac = String(abs % 100).padStart(2, '0');
  const body = (neg ? '-' : '') + whole + '.' + frac;
  const cur = (currency || 'USD').toUpperCase();
  return cur === 'USD' ? '$' + body : cur + ' ' + body;
}

function qTaxLabel(bp) {
  bp = Number(bp) || 0;
  return bp % 100 === 0 ? String(bp / 100) + '%' : (bp / 100).toFixed(2) + '%';
}

// ── the screen ────────────────────────────────────────────────────────────────────────────────

TAB_RENDERERS['quotes'] = function quotesRenderer() {
  return pageHeader('Quotes',
      'Products and services, quotes for a contact and deal, and the branded page your customer answers on their phone',
      '<button class="btn btn-secondary btn-sm" onclick="qLoadAll()">Refresh</button>' +
      '<button class="btn btn-primary btn-sm" onclick="qOpenForm(null)">+ New quote</button>') +
    '<div class="config-desc" id="quotesGuideLine" style="margin:-4px 0 12px">' +
      'Build a quote from your product list (or free lines): the server adds up the subtotal, ' +
      'takes off the discount, adds the tax rate you type and shows one total on this screen, on ' +
      'the customer\u2019s page and in the PDF. Send it to lock it and get the customer link \u2014 a ' +
      'sent quote is locked, so an edit saves a new version and the same link shows the newest ' +
      'one. When the customer accepts on their phone, the deal\u2019s value updates and the deal ' +
      'moves to the stage you chose.' +
    '</div>' +
    '<div id="qFormBox"></div>' +
    '<div id="qDetailBox"></div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Quotes</h3>' +
      '<div id="qQuotes"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card"><h3 style="margin-top:0">Products and services</h3>' +
      '<div class="config-desc">What you sell — the list every quote line can be picked from.</div>' +
      '<div style="margin-top:10px;max-width:320px"><input type="text" id="qProdFilter" placeholder="Search products and services…" oninput="qRenderProductRows()"></div>' +
      '<div id="qProducts" style="margin-top:10px;max-height:420px;overflow:auto"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
      '<div class="bk-form" style="margin-top:12px">' +
        '<div class="form-group"><label for="qProdName">Name</label><input type="text" id="qProdName" placeholder="e.g. Two movers, 3 hours"></div>' +
        '<div class="form-group"><label for="qProdDesc">Description</label><input type="text" id="qProdDesc" placeholder="What is included"></div>' +
        '<div class="form-group"><label for="qProdPrice">Price ($)</label><input type="number" id="qProdPrice" min="0" step="0.01" placeholder="0.00"></div>' +
        '<div class="form-group"><label for="qProdInterval">Charge</label><select id="qProdInterval">' +
          '<option value="one_off">Once</option><option value="monthly">Monthly</option><option value="quarterly">Quarterly</option><option value="yearly">Yearly</option>' +
        '</select></div>' +
        '<div style="display:flex;gap:8px;flex-wrap:wrap"><button class="btn btn-primary btn-sm" id="qProdSaveBtn" onclick="qSaveProduct()">Add product</button>' +
        '<button class="btn btn-ghost btn-sm" id="qProdCancelBtn" style="display:none" onclick="qCancelProductEdit()">Cancel</button></div>' +
        '<div id="qProdMsg" class="config-desc" style="margin-top:6px"></div>' +
      '</div>' +
    '</div>';
};

TAB_LOADERS['quotes'] = function () { qLoadAll(); };

async function qLoadAll() {
  await Promise.all([qLoadProducts(), qLoadQuotes()]);
  qLoadPickerData();
}

async function qLoadProducts() {
  const el = document.getElementById('qProducts');
  if (!el) return;
  try {
    const d = await API.get('/products');
    Q_STATE.products = (d && d.products) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read the product list: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  qRenderProductRows();
}

function qRenderProductRows() {
  const el = document.getElementById('qProducts');
  if (!el) return;
  if (!Q_STATE.products.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No products or services yet — add the first one below, or add lines directly on a quote.</p>';
    return;
  }
  const q = (((document.getElementById('qProdFilter') || {}).value || '')).trim().toLowerCase();
  const rows = Q_STATE.products.filter(function (p) {
    if (!q) return true;
    return (String(p.name || '') + ' ' + String(p.note || '')).toLowerCase().indexOf(q) >= 0;
  });
  if (!rows.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No product matches &ldquo;' + escapeHtml(q) + '&rdquo;.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Name</th><th>Description</th><th>Price</th><th>Charge</th><th></th></tr></thead><tbody>';
  rows.forEach(function (p) {
    h += '<tr><td><strong>' + escapeHtml(p.name || '') + '</strong>' + (p.is_active === false ? ' <span class="badge badge-muted">retired</span>' : '') + '</td>' +
      '<td>' + escapeHtml(p.note || '—') + '</td>' +
      '<td>' + (p.price_set === false ? '<span class="config-desc">No price set</span>' : escapeHtml(qMoney(Number(p.price_cents) || 0, p.currency || 'USD'))) + '</td>' +
      '<td>' + escapeHtml({ one_off: 'Once', monthly: 'Monthly', quarterly: 'Quarterly', yearly: 'Yearly' }[p.interval] || p.interval || '—') + '</td>' +
      '<td>' +
        '<a href="#" onclick="qEditProduct(\'' + escapeHtmlAttr(p.id) + '\');return false">Edit</a>' +
        (p.is_active === false
          ? ' · <a href="#" onclick="qSetProductActive(\'' + escapeHtmlAttr(p.id) + '\',true);return false">Put back</a>'
          : ' · <a href="#" onclick="qRetireProduct(\'' + escapeHtmlAttr(p.id) + '\');return false">Retire</a>') +
      '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

function qEditProduct(id) {
  const p = (Q_STATE.products || []).filter(function (x) { return String(x.id) === String(id); })[0];
  if (!p) return;
  Q_STATE.editingProduct = p.id;
  const n = document.getElementById('qProdName'), d = document.getElementById('qProdDesc'),
    pr = document.getElementById('qProdPrice'), iv = document.getElementById('qProdInterval');
  if (n) n.value = p.name || '';
  if (d) d.value = p.note || '';
  if (pr) pr.value = p.price_set === false ? '' : ((Number(p.price_cents) || 0) / 100).toFixed(2);
  if (iv) iv.value = p.interval || 'one_off';
  const btn = document.getElementById('qProdSaveBtn'), cx = document.getElementById('qProdCancelBtn'), msg = document.getElementById('qProdMsg');
  if (btn) btn.textContent = 'Save changes';
  if (cx) cx.style.display = '';
  if (msg) msg.innerHTML = '<span class="muted">Editing &ldquo;' + escapeHtml(p.name) + '&rdquo;.</span>';
}

function qCancelProductEdit() {
  Q_STATE.editingProduct = null;
  ['qProdName', 'qProdDesc', 'qProdPrice'].forEach(function (id) { const el = document.getElementById(id); if (el) el.value = ''; });
  const iv = document.getElementById('qProdInterval'); if (iv) iv.value = 'one_off';
  const btn = document.getElementById('qProdSaveBtn'), cx = document.getElementById('qProdCancelBtn');
  if (btn) btn.textContent = 'Add product';
  if (cx) cx.style.display = 'none';
}

async function qSaveProduct() {
  const name = ((document.getElementById('qProdName') || {}).value || '').trim();
  const desc = ((document.getElementById('qProdDesc') || {}).value || '').trim();
  const rawPrice = ((document.getElementById('qProdPrice') || {}).value || '').trim();
  const interval = ((document.getElementById('qProdInterval') || {}).value || 'one_off');
  const msg = document.getElementById('qProdMsg');
  if (!name) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">A product needs a name.</span>'; return; }
  const priced = rawPrice !== '';
  const body = { name: name, note: desc, interval: interval };
  if (priced) body.price_cents = Math.round((parseFloat(rawPrice) || 0) * 100);
  try {
    if (Q_STATE.editingProduct) {
      await API.patch('/products/' + encodeURIComponent(Q_STATE.editingProduct), body);
      if (msg) msg.innerHTML = '<span style="color:var(--success)">Saved &ldquo;' + escapeHtml(name) + '&rdquo;.</span>';
      qCancelProductEdit();
    } else {
      body.price_set = priced;
      await API.post('/products', body);
      if (msg) msg.innerHTML = '<span style="color:var(--success)">Product added.</span>';
      ['qProdName', 'qProdDesc', 'qProdPrice'].forEach(function (id) { const el = document.getElementById(id); if (el) el.value = ''; });
    }
    qLoadProducts();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function qSetProductActive(id, active) {
  const p = (Q_STATE.products || []).filter(function (x) { return String(x.id) === String(id); })[0];
  try {
    await API.patch('/products/' + encodeURIComponent(id), { name: (p && p.name) || 'Product', is_active: active });
    qLoadProducts();
  } catch (e) { window.alert('Could not update it: ' + (e.message || e)); }
}

function qRetireProduct(id) {
  if (!confirmThen('Retire this product? It stays on quotes that already have it; it can no longer be picked for a new line.')) return;
  qSetProductActive(id, false);
}

async function qLoadQuotes() {
  const el = document.getElementById('qQuotes');
  if (!el) return;
  try {
    const d = await API.get('/quotes');
    Q_STATE.quotes = (d && d.quotes) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read quotes: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!Q_STATE.quotes.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No quotes yet. Press <strong>+ New quote</strong> to make the first one.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Quote</th><th>Customer</th><th>Deal</th><th>Status</th><th>Total</th><th>Valid until</th></tr></thead><tbody>';
  Q_STATE.quotes.forEach(function (q) {
    h += '<tr><td><a href="#" onclick="qOpenQuote(\'' + escapeHtmlAttr(q.id) + '\');return false"><strong>' + escapeHtml(q.quote_number) + '</strong></a>' +
        (q.version > 1 ? ' <span class="badge badge-muted">v' + q.version + '</span>' : '') + '</td>' +
      '<td>' + escapeHtml(q.customer_name || q.customer_email || '—') + '</td>' +
      '<td>' + escapeHtml(q.deal_name || '—') + '</td>' +
      '<td>' + qStatusBadge(q.status) + '</td>' +
      '<td>' + escapeHtml(q.total) + '</td>' +
      '<td>' + escapeHtml(q.expires_date || '—') + '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

async function qLoadPickerData() {
  try {
    const d = await API.get('/contacts?limit=100');
    Q_STATE.contacts = (d && d.contacts) || [];
  } catch (_) { Q_STATE.contacts = Q_STATE.contacts || []; }
  try {
    const d = await API.get('/deals?per_page=100');
    Q_STATE.deals = (d && d.deals) || [];
  } catch (_) { Q_STATE.deals = Q_STATE.deals || []; }
}

async function qSearchContacts() {
  const q = ((document.getElementById('qContactSearch') || {}).value || '').trim();
  try {
    const d = await API.get('/contacts?search=' + encodeURIComponent(q) + '&limit=25');
    Q_STATE.contacts = (d && d.contacts) || [];
    qFillContactSelect(Q_STATE.form && Q_STATE.form.contact_id);
  } catch (e) { toast('Contacts: ' + e.message, 'error'); }
}

function qFillContactSelect(selected) {
  const sel = document.getElementById('qContactId');
  if (!sel) return;
  let opts = '<option value="">Pick a contact…</option>';
  (Q_STATE.contacts || []).forEach(function (c) {
    const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || c.id;
    opts += '<option value="' + escapeHtmlAttr(c.id) + '"' + (String(c.id) === String(selected) ? ' selected' : '') + '>' +
      escapeHtml(name + (c.email ? ' — ' + c.email : '')) + '</option>';
  });
  sel.innerHTML = opts;
}

function qFillDealSelect(selected) {
  const sel = document.getElementById('qDealId');
  if (!sel) return;
  let opts = '<option value="">No deal (quote goes to the contact only)</option>';
  (Q_STATE.deals || []).forEach(function (d) {
    opts += '<option value="' + escapeHtmlAttr(d.id) + '"' + (String(d.id) === String(selected) ? ' selected' : '') + '>' +
      escapeHtml((d.name || 'Deal') + (d.contact_name ? ' — ' + d.contact_name : '')) + '</option>';
  });
  sel.innerHTML = opts;
}

// ── the quote form (create a draft, or edit) ────────────────────────────────────────────────

function qEmptyItem(product) {
  return {
    product_id: product ? product.id : null,
    name: product ? product.name : '',
    description: product ? (product.note || '') : '',
    quantity: 1,
    unit_price_cents: product ? (Number(product.price_cents) || 0) : 0
  };
}

function qOpenForm(detail) {
  const isEdit = !!(detail && detail.id);
  Q_STATE.form = {
    id: isEdit ? detail.id : null,
    contact_id: isEdit ? detail.contact_id : null,
    deal_id: isEdit ? detail.deal_id : null,
    notes: isEdit ? (detail.notes || '') : '',
    terms: isEdit ? (detail.terms || '') : '',
    discount_cents: isEdit ? (detail.discount_cents || 0) : 0,
    tax_rate_percent: isEdit ? (detail.tax_rate_percent || 0) : 0,
    expires_in_days: 14,
    accepted_stage_id: isEdit ? detail.accepted_stage_id : null,
    require_signature: isEdit ? !!detail.require_signature : false,
    items: isEdit ? (detail.items || []).map(function (i) {
      return { product_id: i.product_id || null, name: i.name || '', description: i.description || '',
        quantity: Number(i.quantity) || 1, unit_price_cents: Number(i.unit_price_cents) || 0 };
    }) : []
  };
  if (!isEdit) {
    const p = (Q_STATE.products || []).filter(function (x) { return x.is_active !== false && x.price_set !== false; })[0];
    if (p) Q_STATE.form.items.push(qEmptyItem(p));
  }
  const box = document.getElementById('qFormBox');
  if (!box) return;
  box.innerHTML = qFormHtml(isEdit);
  qRenderItems();
  qFillContactSelect(Q_STATE.form.contact_id);
  qFillDealSelect(Q_STATE.form.deal_id);
  qLoadStages(Q_STATE.form.deal_id, Q_STATE.form.accepted_stage_id);
  if (box.scrollIntoView) box.scrollIntoView({ block: 'start', behavior: 'smooth' });
}

function qFormHtml(isEdit) {
  let prodOpts = '';
  (Q_STATE.products || []).filter(function (p) { return p.is_active !== false; }).forEach(function (p) {
    prodOpts += '<option value="' + escapeHtmlAttr(p.id) + '">' + escapeHtml(p.name + (p.price_set === false ? '' : ' — ' + qMoney(Number(p.price_cents) || 0, p.currency || 'USD'))) + '</option>';
  });
  return card(isEdit ? 'Edit quote ' + escapeHtml(Q_STATE.detail ? Q_STATE.detail.quote_number : '') : 'New quote',
    '<div class="form-group"><label>Who is it for?</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap"><input type="text" id="qContactSearch" placeholder="Search contacts by name or email" style="flex:1;min-width:180px">' +
      '<button class="btn btn-secondary btn-sm" onclick="qSearchContacts()">Search</button></div>' +
      '<select id="qContactId" onchange="qFormField(\'contact_id\', this.value)"></select></div>' +
    '<div class="form-group"><label>Deal (optional — accepting updates this deal\u2019s value)</label>' +
      '<select id="qDealId" onchange="qDealChanged()"></select></div>' +
    '<div class="form-group" id="qStageWrap" style="display:none"><label>When accepted, move the deal to</label>' +
      '<select id="qAcceptedStageId" onchange="qFormField(\'accepted_stage_id\', this.value || null)"></select>' +
      '<small style="color:var(--text-secondary)">Pick the stage the deal moves to the moment the customer accepts. Add a Quoted stage on the Pipelines screen if yours does not have one.</small></div>' +
    '<div class="form-group"><label>Line items</label>' +
      '<div id="qItems"></div>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:6px">' +
        '<button class="btn btn-secondary btn-sm" onclick="qAddItem()">+ Add line</button>' +
        (prodOpts ? '<select id="qAddProductPick" style="max-width:260px"><option value="">Add from product list…</option>' + prodOpts + '</select>' +
          '<button class="btn btn-secondary btn-sm" onclick="qAddFromProduct()">Add product line</button>' : '') +
      '</div></div>' +
    '<div style="display:flex;gap:12px;flex-wrap:wrap">' +
      '<div class="form-group"><label>Discount ($)</label><input type="number" id="qDiscount" min="0" step="0.01" value="' + ((Number(Q_STATE.form.discount_cents) || 0) / 100).toFixed(2) + '" oninput="qPreviewTotals()"></div>' +
      '<div class="form-group"><label>Tax rate (%) — what you enter is what is charged</label><input type="number" id="qTaxRate" min="0" max="100" step="0.01" value="' + (Number(Q_STATE.form.tax_rate_percent) || 0) + '" oninput="qPreviewTotals()"></div>' +
      '<div class="form-group"><label>Expires in (days)</label><input type="number" id="qExpiryDays" min="1" max="3650" value="' + (Q_STATE.form.expires_in_days || 14) + '"></div>' +
    '</div>' +
    '<div id="qPreviewTotals" class="config-desc" style="margin:4px 0 10px"></div>' +
    '<div class="form-group"><label>Notes (shown to the customer)</label><textarea id="qNotes" rows="2">' + escapeHtml(Q_STATE.form.notes || '') + '</textarea></div>' +
    '<div class="form-group"><label>Terms</label><textarea id="qTerms" rows="2">' + escapeHtml(Q_STATE.form.terms || '') + '</textarea></div>' +
    // kanban t_f606caf8 (Card 5): "Require signature" — sending then emails the signer a signing
    // page (type or draw a name, tick the consent box); the plain Accept button is refused.
    '<div class="form-group"><label style="display:flex;gap:8px;align-items:center;cursor:pointer"><input type="checkbox" id="qRequireSig"' + (Q_STATE.form.require_signature ? ' checked' : '') + ' style="width:auto"> Require signature before this quote can be accepted</label>' +
      '<small style="color:var(--text-secondary)">When ticked, sending the quote emails the customer a signing link. They type or draw their name and tick the box agreeing to sign electronically; signing accepts the quote and records the signing record. Leave it off to keep the plain Accept button.</small></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<button class="btn btn-primary btn-sm" id="qSaveBtn" onclick="qSaveQuote()">' + (isEdit ? 'Save changes' : 'Save draft') + '</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="qCloseForm()">Cancel</button>' +
    '</div>' +
    '<div id="qFormMsg" class="config-desc" style="margin-top:6px"></div>', '');
}

function qFormField(key, value) {
  if (!Q_STATE.form) return;
  Q_STATE.form[key] = value;
}

function qDealChanged() {
  if (!Q_STATE.form) return;
  const did = ((document.getElementById('qDealId') || {}).value) || null;
  Q_STATE.form.deal_id = did;
  Q_STATE.form.accepted_stage_id = null;
  qLoadStages(did, null);
}

async function qLoadStages(dealId, selected) {
  const wrap = document.getElementById('qStageWrap');
  const sel = document.getElementById('qAcceptedStageId');
  if (!wrap || !sel) return;
  if (!dealId) { wrap.style.display = 'none'; sel.innerHTML = ''; return; }
  const deal = (Q_STATE.deals || []).filter(function (d) { return String(d.id) === String(dealId); })[0];
  if (!deal) { wrap.style.display = 'none'; return; }
  try {
    const d = await API.get('/pipelines/' + encodeURIComponent(deal.pipeline_id) + '/stages');
    const stages = famList(d, 'stages');
    const quoted = stages.filter(function (s) { return String(s.name || '').toLowerCase() === 'quoted'; })[0];
    let pick = selected || (quoted ? quoted.id : (deal.stage_id || null));
    let opts = '';
    stages.forEach(function (s) {
      opts += '<option value="' + escapeHtmlAttr(s.id) + '"' + (String(s.id) === String(pick) ? ' selected' : '') + '>' +
        escapeHtml(s.name) + (String(s.name || '').toLowerCase() === 'quoted' ? ' (Quoted)' : '') + '</option>';
    });
    sel.innerHTML = opts;
    wrap.style.display = '';
    Q_STATE.form.accepted_stage_id = pick || null;
  } catch (e) { wrap.style.display = 'none'; }
}

function qRenderItems() {
  const el = document.getElementById('qItems');
  if (!el || !Q_STATE.form) return;
  if (!Q_STATE.form.items.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0 0 6px">No lines yet — add a product line or a custom line.</p>';
    qPreviewTotals();
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Item</th><th>Description</th><th>Qty</th><th>Unit price ($)</th><th>Line total</th><th></th></tr></thead><tbody>';
  Q_STATE.form.items.forEach(function (it, i) {
    h += '<tr>' +
      '<td><input type="text" data-qi="name" data-i="' + i + '" value="' + escapeHtmlAttr(it.name || '') + '" oninput="qItemChanged(' + i + ')" style="min-width:120px"></td>' +
      '<td><input type="text" data-qi="description" data-i="' + i + '" value="' + escapeHtmlAttr(it.description || '') + '" oninput="qItemChanged(' + i + ')" style="min-width:140px"></td>' +
      '<td><input type="number" data-qi="quantity" data-i="' + i + '" min="0.001" step="any" value="' + (Number(it.quantity) || 1) + '" oninput="qItemChanged(' + i + ')" style="width:76px"></td>' +
      '<td><input type="number" data-qi="unit" data-i="' + i + '" min="0" step="0.01" value="' + ((Number(it.unit_price_cents) || 0) / 100).toFixed(2) + '" oninput="qItemChanged(' + i + ')" style="width:104px"></td>' +
      '<td id="qLineTotal' + i + '">' + escapeHtml(qMoney(qLineTotalCents(it), 'USD')) + '</td>' +
      '<td><a href="#" onclick="qRemoveItem(' + i + ');return false" title="Remove line">✕</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
  qPreviewTotals();
}

function qLineTotalCents(it) {
  const unit = Number(it.unit_price_cents) || 0;
  const qty = Number(it.quantity) || 0;
  return Math.round(unit * qty);
}

function qItemChanged(i) {
  const it = Q_STATE.form && Q_STATE.form.items[i];
  if (!it) return;
  const el = document.querySelector('#qItems [data-qi="name"][data-i="' + i + '"]');
  const de = document.querySelector('#qItems [data-qi="description"][data-i="' + i + '"]');
  const qe = document.querySelector('#qItems [data-qi="quantity"][data-i="' + i + '"]');
  const pe = document.querySelector('#qItems [data-qi="unit"][data-i="' + i + '"]');
  if (el) it.name = el.value;
  if (de) it.description = de.value;
  if (qe) it.quantity = parseFloat(qe.value) || 0;
  if (pe) it.unit_price_cents = Math.round((parseFloat(pe.value) || 0) * 100);
  const lt = document.getElementById('qLineTotal' + i);
  if (lt) lt.textContent = qMoney(qLineTotalCents(it), 'USD');
  qPreviewTotals();
}

function qAddItem() {
  if (!Q_STATE.form) return;
  Q_STATE.form.items.push(qEmptyItem(null));
  qRenderItems();
}

function qAddFromProduct() {
  const sel = document.getElementById('qAddProductPick');
  if (!sel || !sel.value || !Q_STATE.form) return;
  const p = (Q_STATE.products || []).filter(function (x) { return String(x.id) === String(sel.value); })[0];
  if (p) { Q_STATE.form.items.push(qEmptyItem(p)); qRenderItems(); }
  sel.value = '';
}

function qRemoveItem(i) {
  if (!Q_STATE.form) return;
  Q_STATE.form.items.splice(i, 1);
  qRenderItems();
}

function qPreviewTotals() {
  const el = document.getElementById('qPreviewTotals');
  if (!el || !Q_STATE.form) return;
  let subtotal = 0;
  Q_STATE.form.items.forEach(function (it) { subtotal += qLineTotalCents(it); });
  const discEl = document.getElementById('qDiscount');
  const taxEl = document.getElementById('qTaxRate');
  const discount = Math.min(subtotal, Math.max(0, Math.round((parseFloat((discEl || {}).value) || 0) * 100)));
  const taxBp = Math.round((parseFloat((taxEl || {}).value) || 0) * 100);
  const taxable = subtotal - discount;
  const tax = Math.round((taxable * taxBp) / 10000);
  el.innerHTML = 'Subtotal <strong>' + escapeHtml(qMoney(subtotal, 'USD')) + '</strong> · Discount <strong>-' + escapeHtml(qMoney(discount, 'USD')) +
    '</strong> · Tax (' + escapeHtml(qTaxLabel(taxBp)) + ') <strong>' + escapeHtml(qMoney(tax, 'USD')) +
    '</strong> · Total <strong>' + escapeHtml(qMoney(taxable + tax, 'USD')) + '</strong> — the server calculates the saved totals.';
}

function qCloseForm() {
  Q_STATE.form = null;
  const box = document.getElementById('qFormBox');
  if (box) box.innerHTML = '';
}

async function qSaveQuote() {
  const f = Q_STATE.form;
  if (!f) return;
  const msg = document.getElementById('qFormMsg');
  const contactId = ((document.getElementById('qContactId') || {}).value || '');
  if (!contactId) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Pick the contact this quote is for.</span>'; return; }
  if (!f.items.length) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Add at least one line item.</span>'; return; }
  const body = {
    contact_id: contactId,
    deal_id: ((document.getElementById('qDealId') || {}).value) || null,
    notes: ((document.getElementById('qNotes') || {}).value || ''),
    terms: ((document.getElementById('qTerms') || {}).value || ''),
    expires_in_days: parseInt(((document.getElementById('qExpiryDays') || {}).value) || '14', 10) || 14,
    discount_cents: Math.round((parseFloat(((document.getElementById('qDiscount') || {}).value) || '0') || 0) * 100),
    tax_rate_percent: parseFloat(((document.getElementById('qTaxRate') || {}).value) || '0') || 0,
    accepted_stage_id: ((document.getElementById('qAcceptedStageId') || {}).value) || null,
    require_signature: !!((document.getElementById('qRequireSig') || {}).checked),
    items: f.items.map(function (it) {
      return { product_id: it.product_id || null, name: (it.name || '').trim(), description: (it.description || '').trim(),
        quantity: Number(it.quantity) || 1, unit_price_cents: Number(it.unit_price_cents) || 0 };
    })
  };
  const btn = document.getElementById('qSaveBtn');
  if (btn) btn.disabled = true;
  try {
    let d;
    if (f.id) {
      d = await API.put('/quotes/' + encodeURIComponent(f.id), body);
    } else {
      d = await API.post('/quotes', body);
    }
    Q_STATE.detail = d;
    qCloseForm();
    if (d.new_version) toast('The quote was already sent, so your edit saved as version ' + d.version, 'success');
    else toast('Quote ' + d.quote_number + ' saved', 'success');
    qRenderDetail();
    qLoadQuotes();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
    if (btn) btn.disabled = false;
  }
}

// ── one quote: detail, send, revise, PDF, versions, events ──────────────────────────────────

async function qOpenQuote(id) {
  try {
    Q_STATE.detail = await API.get('/quotes/' + encodeURIComponent(id));
    qRenderDetail();
    const el = document.getElementById('qDetailBox');
    if (el && el.scrollIntoView) el.scrollIntoView({ block: 'start', behavior: 'smooth' });
  } catch (e) { toast('Quote: ' + e.message, 'error'); }
}

function qRenderDetail() {
  const box = document.getElementById('qDetailBox');
  const d = Q_STATE.detail;
  if (!box) return;
  if (!d) { box.innerHTML = ''; return; }
  let items = '';
  (d.items || []).forEach(function (i) {
    items += '<tr><td><strong>' + escapeHtml(i.name || '') + '</strong>' +
      (i.description ? '<div class="config-desc">' + escapeHtml(i.description) + '</div>' : '') + '</td>' +
      '<td>' + escapeHtml(String(i.quantity)) + ' &times; ' + escapeHtml(i.unit_price || '') + '</td>' +
      '<td style="text-align:right">' + escapeHtml(i.line_total || '') + '</td></tr>';
  });
  if (!items) items = '<tr><td colspan="3" class="config-desc">No line items.</td></tr>';
  const isDraft = d.status === 'draft';
  const versions = (d.versions || []).map(function (v) {
    return '<a href="#" onclick="qOpenQuote(\'' + escapeHtmlAttr(v.id) + '\');return false">v' + v.version + ' (' +
      escapeHtml(qStatusLabel(v.status)) + ' · ' + escapeHtml(v.total || '') + ')</a>';
  }).join(' · ');
  const events = (d.events || []).map(function (e) {
    const when = e.created_at ? new Date(e.created_at).toLocaleString() : '';
    return '<div class="config-desc">' + escapeHtml(when) + ' — <strong>' + escapeHtml(e.kind) + '</strong>' +
      (e.message ? ': ' + escapeHtml(e.message) : '') +
      (e.actor_name ? ' (' + escapeHtml(e.actor_name) + ')' : '') + '</div>';
  }).join('') || '<div class="config-desc">No activity yet.</div>';
  const actionBtns =
    (isDraft ? '<button class="btn btn-primary btn-sm" onclick="qSendQuote()">Send quote</button> ' : '') +
    '<button class="btn btn-secondary btn-sm" onclick="qEditDetail()">Edit' + (isDraft ? '' : ' (saves a new version)') + '</button> ' +
    (!isDraft ? '<button class="btn btn-secondary btn-sm" onclick="qReviseQuote()">New version</button> ' : '') +
    '<button class="btn btn-secondary btn-sm" onclick="qDownloadPdf()">Download PDF</button> ' +
    (isDraft ? '<button class="btn btn-ghost btn-sm" onclick="qDeleteQuote()">Delete draft</button>' : '');
  let html =
    '<div class="form-group" style="margin-bottom:8px"><label>Customer link (share this with the customer — it works on a phone)</label>' +
      '<div style="display:flex;gap:8px;flex-wrap:wrap"><input type="text" id="qPublicUrl" readonly value="' + escapeHtmlAttr(d.public_url || '') + '" style="flex:1;min-width:220px">' +
      '<button class="btn btn-secondary btn-sm" onclick="qCopyLink()">Copy link</button>' +
      '<a class="btn btn-secondary btn-sm" href="' + escapeHtmlAttr(d.public_url || '#') + '" target="_blank" rel="noopener">Open customer page</a></div>' +
      '<small style="color:var(--text-secondary)">' + (isDraft ? 'Draft — the link starts working the moment you press Send quote.' : 'The link always shows the newest version that was sent.') + '</small></div>' +
    '<div style="display:flex;gap:12px;flex-wrap:wrap;margin-bottom:10px">' +
      qStatusBadge(d.status) +
      '<span class="config-desc">Quote <strong>' + escapeHtml(d.quote_number) + '</strong> · version ' + d.version + '</span>' +
      (d.customer_name ? '<span class="config-desc">For ' + escapeHtml(d.customer_name) + '</span>' : '') +
      (d.deal_name ? '<span class="config-desc">Deal: ' + escapeHtml(d.deal_name) + (d.deal_stage_name ? ' (' + escapeHtml(d.deal_stage_name) + ')' : '') + '</span>' : '') +
      '<span class="config-desc">Valid until ' + escapeHtml(d.expires_date || '') + '</span>' +
      (d.require_signature ? '<span class="config-desc"><strong>Signature required</strong>' + (d.signing ? ' — ' + escapeHtml(d.signing.status) : '') + (d.signing && d.signing.sign_url ? ' · <a href="' + escapeHtmlAttr(d.signing.sign_url) + '" target="_blank" rel="noopener">Signing page</a>' : '') + '</span>' : '') +
    '</div>' +
    '<table class="data-table"><tbody>' + items + '</tbody></table>' +
    '<div style="max-width:320px;margin-left:auto;margin-top:8px">' +
      '<div style="display:flex;justify-content:space-between"><span>Subtotal</span><span>' + escapeHtml(d.subtotal || '') + '</span></div>' +
      '<div style="display:flex;justify-content:space-between"><span>Discount</span><span>-' + escapeHtml(d.discount || '') + '</span></div>' +
      '<div style="display:flex;justify-content:space-between"><span>Tax (' + escapeHtml(d.tax_rate || '') + ')</span><span>' + escapeHtml(d.tax || '') + '</span></div>' +
      '<div style="display:flex;justify-content:space-between;font-weight:700;border-top:1px solid var(--border);margin-top:4px;padding-top:4px"><span>Total</span><span>' + escapeHtml(d.total || '') + '</span></div>' +
    '</div>' +
    (d.notes ? '<div class="config-desc" style="margin-top:10px"><strong>Notes:</strong> ' + escapeHtml(d.notes) + '</div>' : '') +
    (d.terms ? '<div class="config-desc" style="margin-top:4px"><strong>Terms:</strong> ' + escapeHtml(d.terms) + '</div>' : '') +
    (d.accepted_at ? '<div class="config-desc" style="margin-top:8px;color:var(--success)"><strong>Accepted</strong> ' + escapeHtml(new Date(d.accepted_at).toLocaleString()) + (d.accepted_name ? ' by ' + escapeHtml(d.accepted_name) : '') + '</div>' : '') +
    (d.declined_at ? '<div class="config-desc" style="margin-top:8px;color:var(--error)"><strong>Declined</strong> ' + escapeHtml(new Date(d.declined_at).toLocaleString()) + (d.decline_reason ? ' — ' + escapeHtml(d.decline_reason) : '') + '</div>' : '') +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:12px">' + actionBtns + '</div>' +
    '<div class="config-desc" style="margin-top:10px">Versions: ' + (versions || 'v1') + '</div>' +
    '<div style="margin-top:10px"><strong>Activity</strong>' + events + '</div>';
  box.innerHTML = card('Quote ' + escapeHtml(d.quote_number), html, '');
}

function qCopyLink() {
  const el = document.getElementById('qPublicUrl');
  if (!el) return;
  el.select();
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(el.value).then(function () { toast('Link copied', 'success'); }, function () { toast('Copy failed — select the link and copy it', 'error'); });
  } else {
    try { document.execCommand('copy'); toast('Link copied', 'success'); } catch (_) { toast('Copy failed — select the link and copy it', 'error'); }
  }
}

async function qSendQuote() {
  if (!Q_STATE.detail) return;
  if (!confirmThen('Send this quote? It locks the quote, and the customer link starts working. Further changes save a new version.')) return;
  try {
    Q_STATE.detail = await API.post('/quotes/' + encodeURIComponent(Q_STATE.detail.id) + '/send', {});
    toast('Quote sent', 'success');
    qRenderDetail();
    qLoadQuotes();
  } catch (e) { toast('Send failed: ' + e.message, 'error'); }
}

function qEditDetail() {
  if (Q_STATE.detail) qOpenForm(Q_STATE.detail);
}

async function qReviseQuote() {
  if (!Q_STATE.detail) return;
  try {
    const d = await API.post('/quotes/' + encodeURIComponent(Q_STATE.detail.id) + '/revise', {});
    Q_STATE.detail = d;
    toast('New draft version ' + d.version + ' created', 'success');
    qRenderDetail();
    qLoadQuotes();
  } catch (e) { toast('New version failed: ' + e.message, 'error'); }
}

async function qDeleteQuote() {
  if (!Q_STATE.detail) return;
  if (!confirmThen('Delete this draft quote? This cannot be undone.')) return;
  try {
    await API.del('/quotes/' + encodeURIComponent(Q_STATE.detail.id));
    Q_STATE.detail = null;
    qRenderDetail();
    toast('Draft deleted', 'success');
    qLoadQuotes();
  } catch (e) { toast('Delete failed: ' + e.message, 'error'); }
}

async function qDownloadPdf() {
  if (!Q_STATE.detail) return;
  try {
    const res = await fetch('/api/quotes/' + encodeURIComponent(Q_STATE.detail.id) + '/pdf', {
      headers: { 'Authorization': 'Bearer ' + STATE.token }
    });
    if (!res.ok) throw new Error('PDF request failed (' + res.status + ')');
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    window.open(url, '_blank');
  } catch (e) { toast('PDF: ' + (e.message || e), 'error'); }
}
