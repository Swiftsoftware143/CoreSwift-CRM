/* CoreSwift console module: products
 * PRODUCT CATALOGUE / GALLERY (kanban t_f7f2e9da, Card 13): the seller-facing gallery every
 * payment card hangs off — groups (newsletter/brand), prices, options/variants, images,
 * deliverables, bumps/upsells, restricted coupons, payment links per price, the item report,
 * the public/private/internal visibility, and the Example rows a new account starts with.
 * The lifetime-value lookup and the cross-app SKU map stay at the bottom.
 */

let pvLastRows = [];
let pvGroups = [];
let pvFilter = { group: '', type: '', q: '', active: '' };
let pvOpenId = null;
let pvItem = null;
let pvItemReport = null;
let pvShopSlug = '';
let pvEditing = null;
let pvAddOpen = false;

// ── PURCHASES BOUGHT THROUGH ANOTHER APP (kanban t_c3f1344f) ────────────────────────────────
let pvMappings = [];
let pvUnmapped = [];
let pvMappingEditing = null;

function pvIntervalLabel(iv) {
  return { one_off: 'Once', weekly: 'Weekly', monthly: 'Monthly', quarterly: 'Quarterly', yearly: 'Yearly' }[iv] || (iv || '—');
}

function pvTypeLabel(t) {
  return { product: 'Product', service: 'Service', software: 'Software', package: 'Package' }[t] || (t || 'Product');
}

function pvVisibilityLabel(v) {
  return { public: 'Public', private: 'Private link only', internal: 'Internal' }[v] || (v || 'Private link only');
}

function pvPriceDisplayLabel(v) {
  return { amount: 'The price', from: 'From $X', start_free: 'Start free', quote: 'Request a quote' }[v] || (v || 'The price');
}

function productsShell() {
  return '<h2>Products &amp; Lifetime Value</h2>' +
    '<p class="config-desc" id="productsGuideLine">Your catalogue is grouped by newsletter, brand or company line. Every item carries one or more prices (one-time or recurring), options, images and its own payment link, and it can be Public, a Private link or Internal. A new account starts with Example items — edit one and it becomes a real item, or remove the examples in one click. Public items appear on your public gallery (one page, phone-ready, embeddable on your own website) where a visitor can Book now, Request a quote, Buy now or Start free — the server sets the price, stock is held so the last one sells once, and buying never signs anyone up for marketing.</p>' +
    '<div class="card" style="margin-bottom:18px" id="pvGalleryCard">' +
      '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">' +
        '<h3 style="margin:0">Gallery</h3>' +
        '<div><button class="btn btn-secondary btn-sm" id="pvRemoveExamplesBtn" style="display:none" onclick="pvRemoveExamples()">Remove examples</button> ' +
        '<button class="btn btn-primary btn-sm" id="pvAddToggleBtn" onclick="pvToggleAdd()">+ Add product</button></div>' +
      '</div>' +
      '<div id="pvAddForm" style="display:none;margin-top:12px">' +
        '<div class="bk-form">' +
          '<label>Name<input id="pvNewName" placeholder="e.g. Featured Placement"></label>' +
          '<label>Price ($)<input id="pvNewPrice" type="number" min="0" step="0.01" placeholder="0.00"></label>' +
          '<label>Charged<select id="pvNewInterval"><option value="one_off">Once</option><option value="weekly">Weekly</option><option value="monthly">Monthly</option><option value="quarterly">Quarterly</option><option value="yearly">Yearly</option></select></label>' +
          '<label>Description<textarea id="pvNewDesc" rows="2" placeholder="What the buyer gets"></textarea></label>' +
          '<label>Group<select id="pvNewGroup"></select></label>' +
          '<button class="btn btn-primary btn-sm" id="pvCreateBtn" onclick="pvCreateProduct()">Add product</button>' +
          '<button class="btn btn-secondary btn-sm" onclick="pvToggleAdd()">Cancel</button>' +
        '</div><div id="pvAddMsg" style="margin-top:6px"></div>' +
      '</div>' +
      '<div id="pvFilters" style="margin-top:12px"></div>' +
      '<div id="pvGallery" style="margin-top:12px"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
      '<div id="pvCount" class="muted" style="margin-top:8px"></div>' +
      '<div id="pvShopLink" class="muted" style="margin-top:8px"></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px;display:none" id="pvItemCard"></div>' +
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

// ── GALLERY ─────────────────────────────────────────────────────────────────────────────────

async function pvLoadProducts() {
  const el = document.getElementById('pvGallery');
  if (!el) return;
  let rows = [], groups = [], err = '';
  try {
    const d = await API.get('/products');
    rows = (d && d.products) || [];
    groups = (d && d.groups) || [];
  } catch (e) { err = e.message || String(e); }
  if (err) { el.innerHTML = '<p style="color:var(--danger)">' + escapeHtml(err) + '</p>'; return; }
  pvLastRows = rows;
  pvGroups = groups;
  pvRenderFilters();
  pvRenderGallery();
  pvFillAddGroups();
  await pvFillShopLink();
  if (pvOpenId) pvOpenItem(pvOpenId);
}

// The account's PUBLIC GALLERY address + the one-line embed for its own website. Read from
// GET /account (the account's slug), the same door the calendar screen uses.
async function pvFillShopLink() {
  const el = document.getElementById('pvShopLink');
  if (!el) return;
  if (!pvShopSlug) {
    try {
      const d = await API.get('/account');
      const rows = (d && d.accounts) || [];
      const myId = (STATE.user && STATE.user.account_id) || '';
      const mine = myId ? rows.filter(function (a) { return String(a.id) === String(myId); })[0] : null;
      const row = mine || (rows.length === 1 ? rows[0] : null);
      pvShopSlug = (row && row.slug) || '';
    } catch (e) { pvShopSlug = ''; }
  }
  if (!pvShopSlug) { el.innerHTML = ''; return; }
  const url = location.origin + '/shop/' + encodeURIComponent(pvShopSlug);
  const embed = '<iframe src="' + url + '?embed=1" style="width:100%;height:640px;border:0" title="Shop"></iframe>';
  el.innerHTML = 'Your public gallery: <a href="' + escapeHtmlAttr(url) + '" target="_blank" rel="noopener">' + escapeHtml(url) + '</a>' +
    '<br>Embed it on your website (paste into your page): <code style="font-size:.78rem">' + escapeHtml(embed) + '</code>';
}

function pvFillAddGroups() {
  const sel = document.getElementById('pvNewGroup');
  if (!sel || sel.options.length) return;
  sel.innerHTML = pvGroups.map(function (g) {
    return '<option value="' + escapeHtmlAttr(g.id) + '"' + (g.is_default ? ' selected' : '') + '>' + escapeHtml(g.name) + '</option>';
  }).join('');
}

function pvToggleAdd() {
  pvAddOpen = !pvAddOpen;
  const f = document.getElementById('pvAddForm');
  if (f) f.style.display = pvAddOpen ? '' : 'none';
  if (pvAddOpen) { const n = document.getElementById('pvNewName'); if (n) n.focus(); }
}

function pvRenderFilters() {
  const el = document.getElementById('pvFilters');
  if (!el) return;
  const total = pvLastRows.length;
  const types = [['', 'All'], ['product', 'Products'], ['service', 'Services'], ['software', 'Software'], ['package', 'Packages']];
  let h = '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center">';
  h += '<select id="pvGroupFilter" onchange="pvSetFilter(\'group\',this.value)" style="max-width:240px">' +
    '<option value="">All groups (' + total + ')</option>' +
    pvGroups.map(function (g) {
      const n = pvLastRows.filter(function (r) { return String(r.group_id) === String(g.id); }).length;
      return '<option value="' + escapeHtmlAttr(g.id) + '"' + (String(pvFilter.group) === String(g.id) ? ' selected' : '') + '>' + escapeHtml(g.name) + ' (' + n + ')</option>';
    }).join('') + '</select>';
  h += '<span style="display:inline-flex;gap:4px;flex-wrap:wrap">' +
    types.map(function (t) {
      const on = pvFilter.type === t[0];
      return '<button type="button" class="btn btn-sm ' + (on ? 'btn-primary' : 'btn-secondary') + '" onclick="pvSetFilter(\'type\',\'' + t[0] + '\')">' + t[1] + '</button>';
    }).join('') + '</span>';
  h += '<select id="pvActiveFilter" onchange="pvSetFilter(\'active\',this.value)" style="max-width:160px">' +
    '<option value="">Active &amp; archived</option>' +
    '<option value="1"' + (pvFilter.active === '1' ? ' selected' : '') + '>Active only</option>' +
    '<option value="0"' + (pvFilter.active === '0' ? ' selected' : '') + '>Archived only</option></select>';
  h += '<input id="pvSearch" placeholder="Search name, SKU, category" value="' + escapeHtmlAttr(pvFilter.q) + '" oninput="pvSetFilter(\'q\',this.value)" style="max-width:220px">';
  h += '</div>';
  el.innerHTML = h;
  const ex = pvLastRows.filter(function (r) { return r.is_example; });
  const rb = document.getElementById('pvRemoveExamplesBtn');
  if (rb) rb.style.display = ex.length ? '' : 'none';
}

function pvSetFilter(k, v) {
  pvFilter[k] = v;
  if (k === 'q') {
    pvRenderGallery();
  } else {
    pvRenderFilters();
    pvRenderGallery();
  }
}

function pvVisibleRows() {
  const q = (pvFilter.q || '').trim().toLowerCase();
  return pvLastRows.filter(function (r) {
    if (pvFilter.group && String(r.group_id) !== String(pvFilter.group)) return false;
    if (pvFilter.type && r.item_type !== pvFilter.type) return false;
    if (pvFilter.active === '1' && !r.is_active) return false;
    if (pvFilter.active === '0' && r.is_active) return false;
    if (q) {
      const hay = ((r.name || '') + ' ' + (r.sku || '') + ' ' + (r.category || '') + ' ' + (r.group_name || '')).toLowerCase();
      if (hay.indexOf(q) === -1) return false;
    }
    return true;
  });
}

function pvCardHtml(r) {
  const idAttr = escapeHtmlAttr(r.id);
  const thumb = r.cover_image
    ? '<img src="' + escapeHtml(r.cover_image) + '" alt="' + escapeHtmlAttr(r.name) + '" style="width:100%;height:110px;object-fit:cover;border-radius:8px">'
    : '<div style="height:110px;border-radius:8px;background:#eaf2ff;display:flex;align-items:center;justify-content:center;color:#3730a3;font-weight:600">' + escapeHtml(pvTypeLabel(r.item_type)) + '</div>';
  const meta = pvTypeLabel(r.item_type) + (r.category ? ', ' + r.category : '') + (r.group_name ? ' · ' + r.group_name : '');
  return '<div class="card" style="padding:10px;cursor:pointer" onclick="pvOpenItem(\'' + idAttr + '\')">' +
    thumb +
    '<div style="font-weight:700;margin-top:8px">' + escapeHtml(r.name) +
      (r.is_example ? ' <span class="badge" style="background:#fef3c7;color:#92400e">Example</span>' : '') +
      (r.is_active ? '' : ' <span class="badge">Archived</span>') + '</div>' +
    '<div class="muted" style="font-size:12px;margin-top:2px">' + escapeHtml(meta) + '</div>' +
    '<div style="font-weight:600;margin-top:6px">' + escapeHtml(r.price_summary || '') + '</div>' +
    '<div class="muted" style="font-size:12px">' + escapeHtml(pvVisibilityLabel(r.visibility)) + '</div>' +
    '</div>';
}

function pvRenderGallery() {
  const el = document.getElementById('pvGallery');
  const cnt = document.getElementById('pvCount');
  if (!el) return;
  const rows = pvVisibleRows();
  if (!rows.length) {
    el.innerHTML = '<p class="muted" style="margin:0">No items match these filters.</p>';
  } else {
    el.innerHTML = '<div style="display:grid;grid-template-columns:repeat(auto-fill,minmax(210px,1fr));gap:12px">' +
      rows.map(pvCardHtml).join('') + '</div>';
  }
  if (cnt) cnt.textContent = rows.length + ' item' + (rows.length === 1 ? '' : 's');
}

async function pvCreateProduct() {
  const msg = document.getElementById('pvAddMsg');
  const name = (document.getElementById('pvNewName').value || '').trim();
  const rawPrice = (document.getElementById('pvNewPrice').value || '').trim();
  const interval = document.getElementById('pvNewInterval').value;
  const desc = (document.getElementById('pvNewDesc').value || '').trim();
  const groupEl = document.getElementById('pvNewGroup');
  const group_id = groupEl ? groupEl.value : '';
  if (!name) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">A product needs a name.</span>'; return; }
  const body = { name: name, description: desc, interval: interval, price_cents: Math.round((parseFloat(rawPrice) || 0) * 100) };
  if (group_id) body.group_id = group_id;
  try {
    const d = await API.post('/products', body);
    if (msg) msg.innerHTML = '';
    pvToggleAdd();
    const n = document.getElementById('pvNewName'); if (n) n.value = '';
    const p = document.getElementById('pvNewPrice'); if (p) p.value = '';
    const dd = document.getElementById('pvNewDesc'); if (dd) dd.value = '';
    await pvLoadProducts();
    if (d && d.id) pvOpenItem(d.id);
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function pvRemoveExamples() {
  if (!confirmThen('Remove the Example items? Your own items are never touched.')) return;
  try {
    const d = await API.del('/products/examples');
    toast('Removed ' + ((d && d.removed) || 0) + ' example item(s)', 'success');
    await pvLoadProducts();
  } catch (e) { window.alert('Could not remove them: ' + (e.message || e)); }
}

// ── ITEM DETAIL (the mockup's "2. Item" screen) ─────────────────────────────────────────────

async function pvOpenItem(id) {
  pvOpenId = id;
  const card = document.getElementById('pvItemCard');
  if (!card) return;
  card.style.display = '';
  card.innerHTML = '<div class="loading-wrap"><div class="spinner"></div> Loading item…</div>';
  try {
    const d = await API.get('/products/' + encodeURIComponent(id));
    pvItem = d.product || null;
    let rep = null;
    try { rep = await API.get('/products/' + encodeURIComponent(id) + '/report'); } catch (e) { rep = null; }
    pvItemReport = rep;
  } catch (e) {
    card.innerHTML = '<p style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  pvRenderItem();
  if (card.scrollIntoView) card.scrollIntoView({ block: 'start', behavior: 'smooth' });
}

function pvSel(name, cur, opts) {
  return '<select id="' + name + '">' + opts.map(function (o) {
    return '<option value="' + escapeHtmlAttr(o[0]) + '"' + (String(cur) === String(o[0]) ? ' selected' : '') + '>' + escapeHtml(o[1]) + '</option>';
  }).join('') + '</select>';
}

function pvRenderItem() {
  const p = pvItem;
  const card = document.getElementById('pvItemCard');
  if (!p || !card) return;
  const idAttr = escapeHtmlAttr(p.id);
  const prices = (p.prices || []);
  const firstPrice = prices[0] || { amount_cents: p.price_cents || 0, interval: p.interval || 'one_off' };
  const variants = (p.variants || []);
  const images = (p.images || []);
  const links = (p.payment_links || []);
  const offers = (p.offers || []);
  const coupons = (p.coupons || []);
  const deliv = (p.deliverables || []);
  const nextOpts = ['<option value="">— none —</option>'].concat(
    pvLastRows.filter(function (r) { return String(r.id) !== String(p.id); }).map(function (r) {
      return '<option value="' + escapeHtmlAttr(r.id) + '"' + (String(p.suggest_next_product_id) === String(r.id) ? ' selected' : '') + '>' + escapeHtml(r.name) + '</option>';
    })
  ).join('');
  const groupsOpts = pvGroups.map(function (g) {
    return '<option value="' + escapeHtmlAttr(g.id) + '"' + (String(p.group_id) === String(g.id) ? ' selected' : '') + '>' + escapeHtml(g.name) + '</option>';
  }).join('');
  const rep = pvItemReport || { views: 0, quotes_count: 0, sales_count: 0, revenue_cents: 0, refunds_count: 0 };
  let h = '';
  h += '<div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">' +
    '<h3 style="margin:0">Item: ' + escapeHtml(p.name) + (p.is_example ? ' <span class="badge" style="background:#fef3c7;color:#92400e">Example</span>' : '') + '</h3>' +
    '<div><button class="btn btn-secondary btn-sm" onclick="pvCloseItem()">Close</button></div></div>';

  h += '<div class="bk-form" style="margin-top:12px">';
  h += '<label>Name<input id="pvItemName" value="' + escapeHtmlAttr(p.name) + '"></label>';
  h += '<label>Description<textarea id="pvItemDesc" rows="3">' + escapeHtml(p.description || '') + '</textarea></label>';
  h += '<label>SKU<input id="pvItemSku" value="' + escapeHtmlAttr(p.sku || '') + '"></label>';
  h += '<label>Category<input id="pvItemCategory" value="' + escapeHtmlAttr(p.category || '') + '"></label>';
  h += '<label>Type' + pvSel('pvItemType', p.item_type, [['product', 'Product'], ['service', 'Service'], ['software', 'Software'], ['package', 'Package']]) + '</label>';
  h += '<label>Visibility' + pvSel('pvItemVisibility', p.visibility, [['public', 'Public — shown on the public gallery'], ['private', 'Private link only'], ['internal', 'Internal — never public']]) + '</label>';
  h += '<label>Group<select id="pvItemGroup">' + groupsOpts + '</select><span class="muted" style="font-weight:400">A newsletter, brand or company line. Names are unique inside a group, not across groups.</span></label>';
  h += '<label>Price shown' + pvSel('pvItemDisplay', p.price_display, [['amount', 'The price'], ['from', 'From $X'], ['start_free', 'Start free'], ['quote', 'Request a quote']]) + '</label>';
  h += '<label>First price ($)<input id="pvItemPrice" type="number" min="0" step="0.01" value="' + ((Number(firstPrice.amount_cents || 0)) / 100).toFixed(2) + '"></label>';
  h += '<label>Charged' + pvSel('pvItemInterval', firstPrice.interval || p.interval || 'one_off', [['one_off', 'Once'], ['weekly', 'Weekly'], ['monthly', 'Monthly'], ['quarterly', 'Quarterly'], ['yearly', 'Yearly']]) + '</label>';
  h += '<label>Button<input id="pvItemButton" placeholder="Buy now / Book now / Start free / Request a quote" value="' + escapeHtmlAttr(p.button_label || '') + '"></label>';
  h += '<label>Add-ons<textarea id="pvItemAddons" rows="2" placeholder="One per line, e.g. Signature on delivery">' + escapeHtml(p.addons || '') + '</textarea></label>';
  h += '<label>When viewed, add tag<input id="pvItemTag" value="' + escapeHtmlAttr(p.interest_tag || '') + '" placeholder="interest-delivery"><span class="muted" style="font-weight:400">Viewing the item page (or its tracked link) tags a contact CoreSwift already knows — it can only tag someone already in this account.</span></label>';
  h += '<label>When bought, start<input id="pvItemFlow" value="' + escapeHtmlAttr(p.after_purchase_flow || '') + '" placeholder="New customer welcome"><span class="muted" style="font-weight:400">The after-purchase automation name recorded on this item.</span></label>';
  h += '<label>Suggest next<select id="pvItemNext">' + nextOpts + '</select></label>';
  h += '<label>Tax rate note<input id="pvItemTax" value="' + escapeHtmlAttr(p.tax_note || '') + '"></label>';
  h += '<label>Affiliate commission (basis points)<input id="pvItemBp" type="number" min="1" max="9000" placeholder="leave blank = the affiliate\'s own rate" value="' + (p.affiliate_commission_bp != null ? escapeHtmlAttr(String(p.affiliate_commission_bp)) : '') + '"></label>';
  h += '<label>Stock left<input id="pvItemStock" type="number" min="0" step="1" placeholder="leave blank = unlimited" value="' + (p.stock_remaining != null ? escapeHtmlAttr(String(p.stock_remaining)) : '') + '"><span class="muted" style="font-weight:400">How many are left. Blank = unlimited. Each checkout holds one unit, so two people can never buy the last one; 0 shows Sold out on the page. Voiding an unpaid invoice puts the unit back.</span></label>';
  h += '</div>';
  if (p.slug && p.visibility !== 'internal') {
    h += '<div class="muted" style="margin-top:8px">Public page: <a href="/p/' + encodeURIComponent(p.slug) + '" target="_blank" rel="noopener">/p/' + escapeHtml(p.slug) + '</a>' +
      (p.visibility === 'private' ? ' — opens only from this link (never listed on the gallery).' : ' — listed on the public gallery.') + '</div>';
  }
  h += '<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:10px">' +
    '<button class="btn btn-primary btn-sm" id="pvItemSaveBtn" onclick="pvSaveItem()">Save item</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="pvArchive(' + (p.is_active ? 'false' : 'true') + ')">' + (p.is_active ? 'Archive item' : 'Unarchive item') + '</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="pvCopyTrackedLink()">Copy tracked link</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="pvAddToQuote()">Add to quote</button>' +
    '<button class="btn btn-secondary btn-sm" onclick="pvDeleteItem()">Delete</button>' +
    '</div><div id="pvItemMsg" style="margin-top:6px"></div>';

  // Prices
  h += '<h4 style="margin:16px 0 6px">Prices</h4>';
  h += prices.length ? '<table class="table"><thead><tr><th>Label</th><th>Charged</th><th>Amount</th><th>SKU</th><th>Link</th><th></th></tr></thead><tbody>' +
    prices.map(function (pr) {
      return '<tr><td>' + escapeHtml(pr.label) + '</td><td>' + escapeHtml(pvIntervalLabel(pr.interval)) + '</td><td>' + bkMoney(pr.amount_cents) + '</td><td>' +
        escapeHtml(pr.sku || '—') + '</td><td><button class="btn btn-secondary btn-sm" onclick="pvMakeLink(\'' + escapeHtmlAttr(pr.id) + '\',\'\')">Create payment link</button></td>' +
        '<td style="text-align:right"><button class="btn btn-secondary btn-sm" onclick="pvDeletePrice(\'' + escapeHtmlAttr(pr.id) + '\')">Remove</button></td></tr>';
    }).join('') + '</tbody></table>' : '<p class="muted">No prices yet.</p>';
  h += '<div class="bk-form">' +
    '<label>New price label<input id="pvPriceLabel" placeholder="Monthly"></label>' +
    '<label>Charged<select id="pvPriceInterval"><option value="one_off">Once</option><option value="monthly">Monthly</option><option value="weekly">Weekly</option><option value="quarterly">Quarterly</option><option value="yearly">Yearly</option></select></label>' +
    '<label>Amount ($)<input id="pvPriceAmount" type="number" min="0" step="0.01" placeholder="29.00"></label>' +
    '<label>SKU<input id="pvPriceSku" placeholder="optional"></label>' +
    '<button class="btn btn-primary btn-sm" onclick="pvAddPrice()">Add price</button></div>';

  // Options / variants
  h += '<h4 style="margin:16px 0 6px">Options</h4>';
  h += variants.length ? '<table class="table"><thead><tr><th>Option</th><th>Choice</th><th>SKU</th><th>Own price</th><th></th></tr></thead><tbody>' +
    variants.map(function (v) {
      return '<tr><td>' + escapeHtml(v.option_name) + '</td><td>' + escapeHtml(v.label) + '</td><td>' + escapeHtml(v.sku || '—') + '</td><td>' +
        (v.amount_cents != null ? bkMoney(v.amount_cents) : '<span class="muted">same as price</span>') + '</td>' +
        '<td style="text-align:right"><button class="btn btn-secondary btn-sm" onclick="pvDeleteVariant(\'' + escapeHtmlAttr(v.id) + '\')">Remove</button></td></tr>';
    }).join('') + '</tbody></table>' : '<p class="muted">No options yet.</p>';
  h += '<div class="bk-form">' +
    '<label>Option name<input id="pvVarOpt" placeholder="Size"></label>' +
    '<label>Choice<input id="pvVarLabel" placeholder="Large"></label>' +
    '<label>SKU<input id="pvVarSku" placeholder="optional"></label>' +
    '<label>Own price ($)<input id="pvVarAmount" type="number" min="0" step="0.01" placeholder="optional"></label>' +
    '<button class="btn btn-primary btn-sm" onclick="pvAddVariant()">Add option</button></div>';

  // Images
  h += '<h4 style="margin:16px 0 6px">Images</h4>';
  h += images.length ? '<div style="display:flex;gap:8px;flex-wrap:wrap">' + images.map(function (im) {
    return '<div style="width:120px"><img src="' + escapeHtml(im.url) + '" alt="" style="width:120px;height:80px;object-fit:cover;border-radius:6px;border:1px solid #e5e7eb">' +
      '<div style="margin-top:4px">' + (im.is_cover ? '<span class="badge">Cover</span>' : '<button class="btn btn-secondary btn-sm" onclick="pvSetCover(\'' + escapeHtmlAttr(im.id) + '\')">Make cover</button>') +
      ' <button class="btn btn-secondary btn-sm" onclick="pvDeleteImage(\'' + escapeHtmlAttr(im.id) + '\')">×</button></div></div>';
  }).join('') + '</div>' : '<p class="muted">No images yet.</p>';
  h += '<div class="bk-form">' +
    '<label>Image file<input id="pvImgFile" type="file" accept="image/*"></label>' +
    '<button class="btn btn-primary btn-sm" onclick="pvUploadImage()">Upload image</button>' +
    '<label>or image address<input id="pvImgUrl" placeholder="https://… or /api/public/media/…"></label>' +
    '<button class="btn btn-secondary btn-sm" onclick="pvAddImageUrl()">Add image address</button></div>';

  // Deliverables + checkout relationships
  h += '<h4 style="margin:16px 0 6px">Deliverables</h4>';
  h += deliv.length ? '<ul style="margin:0 0 6px 18px">' + deliv.map(function (f) {
    return '<li>' + escapeHtml(f.title) + ' <span class="muted">(' + escapeHtml(f.kind) + ')</span></li>';
  }).join('') + '</ul>' : '<p class="muted">No digital deliverables yet — attach files on Sales → Invoices → Digital delivery.</p>';
  h += '<h4 style="margin:16px 0 6px">Order bumps &amp; one-click upsells</h4>';
  h += offers.length ? '<ul style="margin:0 0 6px 18px">' + offers.map(function (o) {
    return '<li>' + escapeHtml(o.kind === 'bump' ? 'Order bump' : 'One-click upsell') + ': ' + escapeHtml(o.title) + ' — ' + bkMoney(o.price_cents) + (o.is_active ? '' : ' (off)') + '</li>';
  }).join('') + '</ul>' : '<p class="muted">No bumps or upsells on this item yet — add one on Sales → Invoices → Checkout offers for this item\'s payment link.</p>';
  h += '<h4 style="margin:16px 0 6px">Coupons restricted to this item</h4>';
  h += coupons.length ? '<ul style="margin:0 0 6px 18px">' + coupons.map(function (c) { return '<li><code>' + escapeHtml(c.code) + '</code>' + (c.is_active ? '' : ' (off)') + '</li>'; }).join('') + '</ul>'
    : '<p class="muted">No coupon restricted to this item yet — pick it as the coupon\'s product on Sales → Invoices → Discount codes.</p>';
  h += '<h4 style="margin:16px 0 6px">Payment links</h4>';
  h += links.length ? '<table class="table"><thead><tr><th>Link</th><th>Amount</th><th>State</th><th>Address</th></tr></thead><tbody>' +
    links.map(function (l) {
      return '<tr><td>' + escapeHtml(l.label) + '</td><td>' + bkMoney(l.amount_cents) + ' ' + escapeHtml(l.currency) + '</td><td>' + escapeHtml(l.state) + '</td><td><code>' + escapeHtml(l.public_url || '') + '</code></td></tr>';
    }).join('') + '</tbody></table>' : '<p class="muted">No payment link yet — press "Create payment link" beside a price above.</p>';
  h += '<h4 style="margin:16px 0 6px">Item report</h4>' +
    '<p style="margin:0">Views: <strong>' + escapeHtml(String(rep.views || 0)) + '</strong> · Quotes: <strong>' + escapeHtml(String(rep.quotes_count || 0)) + '</strong> · Sales: <strong>' +
    escapeHtml(String(rep.sales_count || 0)) + '</strong> · Revenue: <strong>' + bkMoney(rep.revenue_cents || 0) + '</strong> · Refunded sales: <strong>' +
    escapeHtml(String(rep.refunds_count || 0)) + '</strong></p>';
  card.innerHTML = h;
}

function pvCloseItem() {
  pvOpenId = null;
  pvItem = null;
  const card = document.getElementById('pvItemCard');
  if (card) { card.style.display = 'none'; card.innerHTML = ''; }
}

async function pvSaveItem() {
  const p = pvItem;
  const msg = document.getElementById('pvItemMsg');
  if (!p) return;
  const fail = function (m) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(m) + '</span>'; };
  const nextVal = document.getElementById('pvItemNext').value;
  const bpRaw = (document.getElementById('pvItemBp').value || '').trim();
  const stockRaw = (document.getElementById('pvItemStock').value || '').trim();
  const body = {
    name: (document.getElementById('pvItemName').value || '').trim(),
    description: document.getElementById('pvItemDesc').value || '',
    sku: document.getElementById('pvItemSku').value || '',
    category: document.getElementById('pvItemCategory').value || '',
    item_type: document.getElementById('pvItemType').value,
    visibility: document.getElementById('pvItemVisibility').value,
    group_id: document.getElementById('pvItemGroup').value,
    price_display: document.getElementById('pvItemDisplay').value,
    price_cents: Math.round((parseFloat(document.getElementById('pvItemPrice').value) || 0) * 100),
    interval: document.getElementById('pvItemInterval').value,
    button_label: document.getElementById('pvItemButton').value || '',
    addons: document.getElementById('pvItemAddons').value || '',
    interest_tag: document.getElementById('pvItemTag').value || '',
    after_purchase_flow: document.getElementById('pvItemFlow').value || '',
    suggest_next_product_id: nextVal || null,
    tax_note: document.getElementById('pvItemTax').value || '',
    affiliate_commission_bp: bpRaw === '' ? null : parseInt(bpRaw, 10),
    stock_remaining: stockRaw === '' ? null : parseInt(stockRaw, 10)
  };
  try {
    await API.patch('/products/' + encodeURIComponent(p.id), body);
    if (msg) msg.innerHTML = '<span style="color:var(--success)">Saved.</span>';
    toast('Item saved', 'success');
    await pvLoadProducts();
    await pvOpenItem(p.id);
  } catch (e) { fail(e.message || String(e)); }
}

async function pvArchive(active) {
  if (!pvItem) return;
  if (!active && !confirmThen('Archive this item? New checkouts stop; purchases and subscriptions already made keep working.')) return;
  try {
    await API.patch('/products/' + encodeURIComponent(pvItem.id), { is_active: active });
    toast(active ? 'Item unarchived' : 'Item archived', 'success');
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert('Could not change it: ' + (e.message || e)); }
}

async function pvDeleteItem() {
  if (!pvItem) return;
  if (!confirmThen('Delete this item? An item that has purchases or subscriptions is refused — archive it instead.')) return;
  try {
    await API.del('/products/' + encodeURIComponent(pvItem.id));
    toast('Item deleted', 'success');
    pvCloseItem();
    await pvLoadProducts();
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvAddPrice() {
  if (!pvItem) return;
  const body = {
    label: (document.getElementById('pvPriceLabel').value || '').trim(),
    interval: document.getElementById('pvPriceInterval').value,
    amount_cents: Math.round((parseFloat(document.getElementById('pvPriceAmount').value) || 0) * 100),
    sku: (document.getElementById('pvPriceSku').value || '').trim() || null
  };
  try {
    await API.post('/products/' + encodeURIComponent(pvItem.id) + '/prices', body);
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvDeletePrice(pid) {
  if (!confirmThen('Remove this price?')) return;
  try {
    await API.del('/products/prices/' + encodeURIComponent(pid));
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvAddVariant() {
  if (!pvItem) return;
  const amt = (document.getElementById('pvVarAmount').value || '').trim();
  const body = {
    option_name: (document.getElementById('pvVarOpt').value || '').trim(),
    label: (document.getElementById('pvVarLabel').value || '').trim(),
    sku: (document.getElementById('pvVarSku').value || '').trim() || null,
    amount_cents: amt === '' ? null : Math.round(parseFloat(amt) * 100)
  };
  try {
    await API.post('/products/' + encodeURIComponent(pvItem.id) + '/variants', body);
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvDeleteVariant(vid) {
  if (!confirmThen('Remove this option?')) return;
  try {
    await API.del('/products/variants/' + encodeURIComponent(vid));
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

function pvMediaToBase64(file) {
  return new Promise(function (resolve, reject) {
    const reader = new FileReader();
    reader.onload = function () {
      const s = String(reader.result || '');
      resolve(s.indexOf(',') >= 0 ? s.slice(s.indexOf(',') + 1) : s);
    };
    reader.onerror = function () { reject(new Error('Could not read that file')); };
    reader.readAsDataURL(file);
  });
}

async function pvUploadImage() {
  if (!pvItem) return;
  const f = document.getElementById('pvImgFile');
  const file = f && f.files && f.files[0];
  if (!file) { toast('Choose an image file first', 'warning'); return; }
  try {
    const b64 = await pvMediaToBase64(file);
    const up = await API.post('/media-library/assets', {
      name: (file.name || 'product image').slice(0, 80),
      purpose: 'general',
      is_published: true,
      data_base64: b64
    });
    const url = (up && up.asset && up.asset.url) || (up && up.asset && up.asset.public_url);
    if (!url) throw new Error('The upload did not return an image address.');
    await API.post('/products/' + encodeURIComponent(pvItem.id) + '/images', { url: url });
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvAddImageUrl() {
  if (!pvItem) return;
  const url = (document.getElementById('pvImgUrl').value || '').trim();
  if (!url) return;
  try {
    await API.post('/products/' + encodeURIComponent(pvItem.id) + '/images', { url: url });
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvSetCover(imgId) {
  try {
    await API.patch('/products/images/' + encodeURIComponent(imgId), { is_cover: true });
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvDeleteImage(imgId) {
  if (!confirmThen('Remove this image?')) return;
  try {
    await API.del('/products/images/' + encodeURIComponent(imgId));
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvMakeLink(priceId, variantId) {
  if (!pvItem) return;
  const body = {};
  if (priceId) body.price_id = priceId;
  if (variantId) body.variant_id = variantId;
  try {
    const d = await API.post('/products/' + encodeURIComponent(pvItem.id) + '/payment-links', body);
    const url = d && d.link && d.link.public_url;
    if (url && navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(url); } catch (e) {}
    }
    toast('Payment link created' + (url ? ': ' + url : ''), 'success');
    await pvLoadProducts();
    await pvOpenItem(pvItem.id);
  } catch (e) { window.alert(e.message || String(e)); }
}

async function pvCopyTrackedLink() {
  if (!pvItem) return;
  try {
    const d = await API.post('/products/' + encodeURIComponent(pvItem.id) + '/tracked-link', {});
    const url = (d && d.url) || '';
    if (url && navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(url); } catch (e) {}
    }
    toast('Copied: ' + url, 'success');
  } catch (e) { window.alert(e.message || String(e)); }
}

function pvAddToQuote() {
  // The quote book owns the line-item picker; jump there with the item in mind.
  try {
    switchTab('quotes');
    toast('Pick "' + ((pvItem && pvItem.name) || 'this item') + '" from the product list in New quote.', 'success');
  } catch (e) { window.alert('Open the Quotes screen and pick this item from the product list.'); }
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