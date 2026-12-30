/* CoreSwift console module: invoices (kanban t_b921e0e6, Card 6)
 * Invoices and payments — invoice records (from scratch or an accepted quote) with line items,
 * discount, tax, due date and an optional deposit; the statuses Draft, Sent, Viewed, Partly paid,
 * Paid, Overdue, Void, Refunded; the branded customer page at /i/<code> with a Pay button (the
 * card is entered on the payment processor's own hosted page — CoreSwift never sees it);
 * Record a payment for cash and cheques; Refund; Void a sent invoice instead of deleting it;
 * and shareable payment links (1/2/3 step checkout, optional/required address, expiry, use
 * limit, attribution); and DISCOUNT CODES (kanban t_c90937c7, Card 6B) — a code book (percent or
 * amount off, an optional product, a total use limit, a per-buyer limit, an expiry and an on/off
 * switch). A code is applied by the buyer on the payment link checkout (the price changes before
 * they pay) or by the operator on an invoice; the server computes the discount and the code never
 * works in another account.
 */

const INV_STATE = {
  invoices: [], links: [], products: [], contacts: [], quotes: [], detail: null,
  formItems: [], showForm: false, editing: null, msg: '', linkForm: false,
  coupons: [], couponForm: false, editingCoupon: null,
  offers: [], offerForm: false, editingOffer: null
};

const INV_STATUSES = ['draft', 'sent', 'viewed', 'partly_paid', 'paid', 'overdue', 'void', 'refunded'];

function invStatusLabel(s) {
  return {
    draft: 'Draft', sent: 'Sent', viewed: 'Viewed', partly_paid: 'Partly paid', paid: 'Paid',
    overdue: 'Overdue', void: 'Void', refunded: 'Refunded'
  }[s] || s;
}

function invStatusBadge(s) {
  const cls = s === 'paid' ? 'badge-success' : (s === 'void' || s === 'overdue' || s === 'refunded') ? 'badge-error'
    : s === 'partly_paid' ? 'badge-warning' : s === 'viewed' ? 'badge-primary' : s === 'sent' ? 'badge-warning' : 'badge-muted';
  return '<span class="badge ' + cls + '">' + escapeHtml(invStatusLabel(s)) + '</span>';
}

function invMoney(cents, currency) {
  const neg = cents < 0;
  const abs = Math.abs(cents || 0);
  const whole = String(Math.floor(abs / 100)).replace(/\B(?=(\d{3})+(?!\d))/g, ',');
  const frac = String(abs % 100).padStart(2, '0');
  const body = (neg ? '-' : '') + whole + '.' + frac;
  const cur = (currency || 'USD').toUpperCase();
  return cur === 'USD' ? '$' + body : cur + ' ' + body;
}

// ── the screen ────────────────────────────────────────────────────────────────────────────────

TAB_RENDERERS['invoices'] = function invoicesRenderer() {
  return pageHeader('Invoices',
      'Invoices, the customer pay page, recorded cash and cheque payments, and shareable payment links',
      '<button class="btn btn-secondary btn-sm" onclick="invLoadAll()">Refresh</button>' +
      '<button class="btn btn-primary btn-sm" onclick="invOpenForm(null)">+ New invoice</button>') +
    '<div class="config-desc" id="invoicesGuideLine" style="margin:-4px 0 12px">' +
      'An invoice is a bill your customer opens on their phone and pays on the payment processor\u2019s own secure page \u2014 ' +
      'the card number never reaches CoreSwift. Send an invoice to lock it: a sent invoice cannot be edited, only voided. ' +
      'Record cash and cheques with Record payment. Refunds lower the invoice and the revenue report. ' +
      'Payment links sell a product to a stranger without a login (1, 2 or 3 steps, optional or required address). ' +
      'Discount codes (percent off or a fixed amount, with an optional product, a use limit, a per-buyer limit and an expiry) ' +
      'are typed by the buyer on the checkout \u2014 the price changes before they pay \u2014 or on an invoice. ' +
      'The server works out the discount and the revenue report counts the money actually taken. ' +
      'Checkout offers add an extra item to a payment link: an order bump is a tick-box on the checkout that joins the SAME charge, ' +
      'and a one-click upsell is offered after the payment and charged to the card the buyer already used \u2014 each accepted offer ' +
      'is its own purchase (and its own refund) tied to the original sale. ' +
      'Affiliates: give a partner a tracked link \u2014 a sale through it earns a percent (or a fixed amount) of the money actually collected, ' +
      'you approve it, and Mark paid records the payout with its reference.' +
      ' Digital delivery: a product can carry files or a link \u2014 after the processor confirms the payment the buyer gets a private download page and the same link in their receipt email, ' +
      'every file link expires, and a full refund ends the access.' +
    '</div>' +
    '<div id="invFormBox">' + invFormHtml() + '</div>' +
    '<div id="invDetailBox"></div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Invoices</h3>' +
      '<div id="invList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Payment links</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">A shareable link that takes a payment from anyone \u2014 no login, no cookie. ' +
      'A paying stranger becomes a contact with the purchase recorded once.</div>' +
      '<div style="margin-bottom:8px"><button class="btn btn-primary btn-sm" onclick="invToggleLinkForm()">+ New payment link</button></div>' +
      '<div id="invLinkFormBox"></div>' +
      '<div id="invLinkList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Checkout offers</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">An extra item offered on a payment link. ' +
      '<strong>Order bump</strong>: a tick-box on the checkout — ticking it adds the item to the same single charge. ' +
      '<strong>One-click upsell</strong>: offered after the payment succeeded, charged to the card the buyer already used ' +
      '(no card details typed again). Each accepted offer is its own purchase row, tied to the buyer and to the original sale, ' +
      'and has its own refund.</div>' +
      '<div style="margin-bottom:8px"><button class="btn btn-primary btn-sm" onclick="invOfferOpenForm(null)">+ New checkout offer</button></div>' +
      '<div id="invOfferFormBox"></div>' +
      '<div id="invOfferList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Discount codes</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">A code your buyer types on the checkout, or you put on an invoice. ' +
      'Percent off or a fixed amount, an optional product, a total use limit, a limit per buyer and an expiry. ' +
      'A code belongs to this account only and is never shared with another account.</div>' +
      '<div style="margin-bottom:8px"><button class="btn btn-primary btn-sm" onclick="invCouponOpenForm(null)">+ New discount code</button></div>' +
      '<div id="invCouponFormBox"></div>' +
      '<div id="invCouponList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Affiliates</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">Each affiliate has their own tracked link (<code>/a/CODE</code>) you can put behind any page. ' +
      'A click records the touch; a purchase through a payment link credits the affiliate whose code the buyer carried (the last touch within the window wins). ' +
      'The rate is a percent of the money actually collected or a fixed amount per sale. An affiliate never earns on their own purchase.</div>' +
      '<div id="invAffSettings" style="margin-bottom:8px"></div>' +
      '<div style="margin-bottom:8px"><button class="btn btn-primary btn-sm" onclick="invAffOpenForm(null)">+ New affiliate</button></div>' +
      '<div id="invAffFormBox"></div>' +
      '<div id="invAffList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Commission ledger</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">One row per credited sale, computed on the money actually collected (after discounts and refunds). ' +
      'Approve a pending commission to make it payable; a refund reverses it.</div>' +
      '<div id="invCommList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Payouts</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">What is owed to each affiliate (the sum of approved commissions, net of refunds), the minimum payout, and Mark paid with the reference. ' +
      'CoreSwift records the payout; it does not send the money.</div>' +
      '<div id="invPayoutView"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Digital delivery</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">Give a product a digital deliverable: one or more files held privately, or a link. ' +
      'When a purchase carrying that product is paid (confirmed by the processor, never by the browser), the buyer gets a private download page — the thank-you page — ' +
      'and the same link in their receipt email. Every file link is per-purchase and expires; a full refund ends the access.</div>' +
      '<div id="invDlFormBox"></div>' +
      '<div id="invDlProducts"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>' +
    '<div class="card" style="margin-bottom:18px"><h3 style="margin-top:0">Digital deliveries</h3>' +
      '<div class="config-desc" style="margin-bottom:8px">Every paid purchase that carries a digital deliverable: its private page, how many times a file was opened, ' +
      'and Revoke / Restore / Resend receipt.</div>' +
      '<div id="invDlList"><div class="loading-wrap"><div class="spinner"></div> Loading…</div></div>' +
    '</div>';
};

TAB_LOADERS['invoices'] = function () { invLoadAll(); };

async function invLoadAll() {
  await Promise.all([invLoadInvoices(), invLoadLinks(), invLoadCoupons(), invLoadOffers(), invLoadAffiliates(), invLoadCommissions(), invLoadPayouts(), invLoadDeliverables(), invLoadDeliveries()]);
  invLoadPickers();
}

async function invLoadInvoices() {
  const el = document.getElementById('invList');
  if (!el) return;
  try {
    const d = await API.get('/invoices');
    INV_STATE.invoices = (d && d.invoices) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read invoices: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.invoices.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No invoices yet. Press <strong>+ New invoice</strong> to make the first one, or turn an accepted quote into an invoice.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Invoice</th><th>Customer</th><th>Status</th><th>Total</th><th>Paid</th><th>Balance</th><th>Due</th></tr></thead><tbody>';
  INV_STATE.invoices.forEach(function (v) {
    h += '<tr><td><a href="#" onclick="invOpen(\'' + escapeHtmlAttr(v.id) + '\');return false"><strong>' + escapeHtml(v.invoice_number) + '</strong></a></td>' +
      '<td>' + escapeHtml(v.contact_name || v.contact_email || '—') + '</td>' +
      '<td>' + invStatusBadge(v.status) + '</td>' +
      '<td>' + escapeHtml(invMoney(v.total_cents, v.currency)) + '</td>' +
      '<td>' + escapeHtml(invMoney(v.paid_cents, v.currency)) + '</td>' +
      '<td>' + escapeHtml(invMoney(v.balance_cents, v.currency)) + '</td>' +
      '<td>' + escapeHtml(v.due_date || '—') + '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

async function invLoadLinks() {
  const el = document.getElementById('invLinkList');
  if (!el) return;
  try {
    const d = await API.get('/invoices/payment-links');
    INV_STATE.links = (d && d.links) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read payment links: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.links.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No payment links yet. Press <strong>+ New payment link</strong>.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Link</th><th>Amount</th><th>Checkout</th><th>Address</th><th>Uses</th><th>State</th><th></th></tr></thead><tbody>';
  INV_STATE.links.forEach(function (l) {
    h += '<tr><td><strong>' + escapeHtml(l.label) + '</strong>' +
        (l.utm_campaign ? '<div class="config-desc" style="margin:0">campaign: ' + escapeHtml(l.utm_campaign) + '</div>' : '') + '</td>' +
      '<td>' + escapeHtml(invMoney(l.amount_cents, l.currency)) + '</td>' +
      '<td>' + escapeHtml(l.checkout_steps + ' step' + (l.checkout_steps === 1 ? '' : 's')) + '</td>' +
      '<td>' + escapeHtml(l.address_mode === 'off' ? 'Not asked' : l.address_mode === 'required' ? 'Required' : 'Optional') + '</td>' +
      '<td>' + escapeHtml(String(l.uses_count || 0)) + (l.max_uses ? ' / ' + escapeHtml(String(l.max_uses)) : '') + '</td>' +
      '<td>' + (l.state === 'open' ? '<span class="badge badge-success">Open</span>' : '<span class="badge badge-muted">Closed</span>') + '</td>' +
      '<td><a href="#" onclick="invCopyLink(\'' + escapeHtmlAttr(l.public_url) + '\');return false">Copy link</a> · ' +
        '<a href="#" onclick="invToggleLink(\'' + escapeHtmlAttr(l.id) + '\',' + (l.is_active ? 'false' : 'true') + ');return false">' + (l.is_active ? 'Turn off' : 'Turn on') + '</a> · ' +
        '<a href="#" onclick="invDeleteLink(\'' + escapeHtmlAttr(l.id) + '\');return false">Delete</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

function invCopyLink(url) {
  try { navigator.clipboard.writeText(url); } catch (_) {}
  window.alert('Link copied:\n' + url);
}

function invToggleLinkForm() {
  INV_STATE.linkForm = !INV_STATE.linkForm;
  const box = document.getElementById('invLinkFormBox');
  if (box) box.innerHTML = INV_STATE.linkForm ? invLinkFormHtml() : '';
}

async function invLoadPickers() {
  try {
    const d = await API.get('/contacts?limit=100');
    INV_STATE.contacts = (d && d.contacts) || [];
  } catch (_) {}
  try {
    const d = await API.get('/products');
    INV_STATE.products = (d && d.products) || [];
  } catch (_) {}
  try {
    const d = await API.get('/quotes?status=accepted');
    INV_STATE.quotes = (d && d.quotes) || [];
  } catch (_) {}
}

function invContactOptions(selected) {
  let h = '<option value="">Choose a contact…</option>';
  (INV_STATE.contacts || []).forEach(function (c) {
    const name = ((c.first_name || '') + ' ' + (c.last_name || '')).trim() || c.email || 'Contact';
    h += '<option value="' + escapeHtmlAttr(c.id) + '"' + (String(selected) === String(c.id) ? ' selected' : '') + '>' +
      escapeHtml(name + (c.email ? ' · ' + c.email : '')) + '</option>';
  });
  return h;
}

function invProductOptions() {
  let h = '<option value="">Free line…</option>';
  (INV_STATE.products || []).forEach(function (p) {
    h += '<option value="' + escapeHtmlAttr(p.id) + '" data-price="' + (Number(p.price_cents) || 0) + '" data-name="' + escapeHtmlAttr(p.name || '') + '">' +
      escapeHtml(p.name || 'Product') + '</option>';
  });
  return h;
}

function invQuoteOptions() {
  let h = '<option value="">Choose an accepted quote…</option>';
  (INV_STATE.quotes || []).forEach(function (q) {
    h += '<option value="' + escapeHtmlAttr(q.id) + '">' + escapeHtml(q.quote_number + ' — ' + (q.customer_name || q.customer_email || '') + ' — ' + (q.total || '')) + '</option>';
  });
  return h;
}

// ── the invoice form ───────────────────────────────────────────────────────────────────────────

function invFormHtml() {
  if (!INV_STATE.showForm) return '';
  const items = INV_STATE.formItems;
  let rows = '';
  items.forEach(function (it, i) {
    rows += '<tr>' +
      '<td><select onchange="invLineProduct(' + i + ', this)">' + invProductOptions() + '</select></td>' +
      '<td><input type="text" value="' + escapeHtmlAttr(it.name || '') + '" placeholder="Line name" oninput="invLineField(' + i + ',\'name\',this.value)"></td>' +
      '<td style="width:80px"><input type="number" step="0.01" min="0.01" value="' + ((Number(it.quantity) || 1)) + '" oninput="invLineField(' + i + ',\'quantity\',this.value)"></td>' +
      '<td style="width:120px"><input type="number" step="0.01" min="0" value="' + ((Number(it.unit_price_cents) || 0) / 100).toFixed(2) + '" oninput="invLineField(' + i + ',\'price\',this.value)"></td>' +
      '<td><a href="#" onclick="invRemoveLine(' + i + ');return false">✕</a></td></tr>';
    // reflect a picked product in the select
  });
  let quoteOpts = invQuoteOptions();
  return '<div class="card" style="margin-bottom:16px"><h3 style="margin-top:0">New invoice</h3>' +
    (INV_STATE.quotes.length ? '<div style="display:flex;gap:8px;align-items:end;margin-bottom:12px;flex-wrap:wrap">' +
      '<div class="form-group" style="margin:0;min-width:280px"><label for="invQuotePick">From an accepted quote</label><select id="invQuotePick">' + quoteOpts + '</select></div>' +
      '<button class="btn btn-secondary btn-sm" onclick="invCreateFromQuote()">Invoice this quote</button></div>' : '') +
    '<div class="bk-form">' +
      '<div class="form-group"><label for="invContact">Customer</label><select id="invContact">' + invContactOptions(null) + '</select></div>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
        '<div class="form-group"><label for="invDue">Due in (days)</label><input type="number" id="invDue" min="0" value="14"></div>' +
        '<div class="form-group"><label for="invTax">Tax (%)</label><input type="number" id="invTax" step="0.01" min="0" value="0"></div>' +
        '<div class="form-group"><label for="invDiscount">Discount ($)</label><input type="number" id="invDiscount" step="0.01" min="0" value="0"></div>' +
        '<div class="form-group"><label for="invCouponCode">Discount code (optional)</label><input type="text" id="invCouponCode" placeholder="e.g. SAVE20"></div>' +
      '</div>' +
      '<div class="config-desc" style="margin:-6px 0 8px">A discount code sets the discount and replaces the Discount box \u2014 leave the box at 0 when you type a code.</div>' +
      '<div style="display:flex;gap:10px;flex-wrap:wrap">' +
        '<div class="form-group"><label for="invDeposit">Deposit ($, optional)</label><input type="number" id="invDeposit" step="0.01" min="0" placeholder="0.00"></div>' +
        '<div class="form-group"><label for="invDepositPct">or deposit (%)</label><input type="number" id="invDepositPct" step="0.01" min="0" max="100" placeholder="e.g. 30"></div>' +
      '</div>' +
      '<div class="form-group"><label>Lines</label>' +
        '<table class="data-table"><thead><tr><th>Product</th><th>Name</th><th>Qty</th><th>Unit price ($)</th><th></th></tr></thead><tbody>' +
        rows + '</tbody></table>' +
        '<button class="btn btn-ghost btn-sm" style="margin-top:6px" onclick="invAddLine()">+ Add line</button></div>' +
      '<div class="form-group"><label for="invNotes">Notes</label><input type="text" id="invNotes" placeholder="Shown on the customer page"></div>' +
      '<div class="form-group"><label for="invTerms">Terms</label><input type="text" id="invTerms" placeholder="e.g. Net 14"></div>' +
      '<div style="display:flex;gap:8px"><button class="btn btn-primary btn-sm" onclick="invSave()">Save draft</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="invCloseForm()">Cancel</button></div>' +
      '<div id="invFormMsg" class="config-desc" style="margin-top:6px"></div>' +
    '</div></div>';
}

function invOpenForm() {
  INV_STATE.showForm = true;
  INV_STATE.formItems = [{ product_id: null, name: '', quantity: 1, unit_price_cents: 0 }];
  const box = document.getElementById('invFormBox');
  if (box) box.innerHTML = invFormHtml();
}

function invCloseForm() {
  INV_STATE.showForm = false;
  const box = document.getElementById('invFormBox');
  if (box) box.innerHTML = '';
}

function invAddLine() {
  INV_STATE.formItems.push({ product_id: null, name: '', quantity: 1, unit_price_cents: 0 });
  const box = document.getElementById('invFormBox');
  if (box) box.innerHTML = invFormHtml();
}

function invRemoveLine(i) {
  INV_STATE.formItems.splice(i, 1);
  const box = document.getElementById('invFormBox');
  if (box) box.innerHTML = invFormHtml();
}

function invLineField(i, field, value) {
  const it = INV_STATE.formItems[i];
  if (!it) return;
  if (field === 'quantity') it.quantity = Number(value) || 1;
  else if (field === 'price') it.unit_price_cents = Math.round((parseFloat(value) || 0) * 100);
  else if (field === 'name') it.name = value;
}

function invLineProduct(i, sel) {
  const it = INV_STATE.formItems[i];
  if (!it) return;
  const opt = sel.options[sel.selectedIndex];
  it.product_id = sel.value || null;
  if (sel.value && opt) {
    it.name = opt.getAttribute('data-name') || it.name;
    it.unit_price_cents = Number(opt.getAttribute('data-price') || 0);
  }
  const box = document.getElementById('invFormBox');
  if (box) box.innerHTML = invFormHtml();
}

async function invSave() {
  const msg = document.getElementById('invFormMsg');
  const contact_id = ((document.getElementById('invContact') || {}).value || '');
  if (!contact_id) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Choose the customer.</span>'; return; }
  const items = (INV_STATE.formItems || []).filter(function (it) { return it.name || it.product_id; }).map(function (it) {
    const o = { quantity: it.quantity || 1, unit_price_cents: it.unit_price_cents || 0 };
    if (it.product_id) o.product_id = it.product_id;
    if (it.name) o.name = it.name;
    return o;
  });
  if (!items.length) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Add at least one line.</span>'; return; }
  const couponCode = ((document.getElementById('invCouponCode') || {}).value || '').trim();
  const body = {
    contact_id: contact_id,
    items: items,
    due_in_days: Number((document.getElementById('invDue') || {}).value || 14),
    tax_rate_percent: Number((document.getElementById('invTax') || {}).value || 0),
    discount_cents: couponCode ? 0 : Math.round((parseFloat((document.getElementById('invDiscount') || {}).value || '0') || 0) * 100),
    notes: (document.getElementById('invNotes') || {}).value || '',
    terms: (document.getElementById('invTerms') || {}).value || ''
  };
  if (couponCode) body.coupon_code = couponCode;
  const dep = parseFloat((document.getElementById('invDeposit') || {}).value || '');
  const depPct = parseFloat((document.getElementById('invDepositPct') || {}).value || '');
  if (!isNaN(dep) && dep > 0) body.deposit_cents = Math.round(dep * 100);
  if (!isNaN(depPct) && depPct > 0) body.deposit_percent = depPct;
  try {
    const d = await API.post('/invoices', body);
    invCloseForm();
    invLoadInvoices();
    if (d && d.invoice) invOpen(d.invoice.id);
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invCreateFromQuote() {
  const qid = ((document.getElementById('invQuotePick') || {}).value || '');
  const msg = document.getElementById('invFormMsg');
  if (!qid) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Pick an accepted quote first.</span>'; return; }
  try {
    const d = await API.post('/invoices/from-quote', { quote_id: qid });
    invCloseForm();
    invLoadInvoices();
    if (d && d.invoice) invOpen(d.invoice.id);
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

// ── the invoice detail ─────────────────────────────────────────────────────────────────────────

async function invOpen(id) {
  const box = document.getElementById('invDetailBox');
  if (!box) return;
  let d;
  try {
    d = await API.get('/invoices/' + encodeURIComponent(id));
  } catch (e) {
    box.innerHTML = '<div class="card"><p style="color:var(--error);margin:0">Could not open the invoice: ' + escapeHtml(e.message || String(e)) + '</p></div>';
    return;
  }
  INV_STATE.detail = d.invoice;
  box.innerHTML = invDetailHtml(d.invoice);
}

function invDetailHtml(v) {
  if (!v) return '';
  const cur = v.currency;
  let items = '';
  (v.items || []).forEach(function (it) {
    items += '<tr><td>' + escapeHtml(it.name) + (it.description ? '<div class="config-desc" style="margin:0">' + escapeHtml(it.description) + '</div>' : '') + '</td>' +
      '<td class="num">' + escapeHtml(it.quantity) + ' × ' + escapeHtml(invMoney(it.unit_price_cents, cur)) + '</td>' +
      '<td class="num">' + escapeHtml(invMoney(it.line_total_cents, cur)) + '</td></tr>';
  });
  let pays = '';
  (v.payments || []).forEach(function (p) {
    pays += '<tr><td>' + escapeHtml(p.kind) + (p.provider ? ' · ' + escapeHtml(p.provider) : '') + (p.provider_txn_id ? ' · ' + escapeHtml(p.provider_txn_id) : '') + '</td>' +
      '<td class="num">' + escapeHtml(invMoney(p.amount_cents, cur)) + '</td>' +
      '<td>' + escapeHtml(p.status) + (p.refunded_cents ? ' (refunded ' + escapeHtml(invMoney(p.refunded_cents, cur)) + ')' : '') + '</td>' +
      '<td>' + escapeHtml(p.paid_at || p.created_at || '') + '</td>' +
      '<td>' + (p.status === 'succeeded' && p.refundable_cents > 0 ? '<a href="#" onclick="invRefund(\'' + escapeHtmlAttr(v.id) + '\',\'' + escapeHtmlAttr(p.id) + '\',' + p.refundable_cents + ',' + Math.round(p.refundable_cents) + ');return false">Refund</a>' : '') + '</td></tr>';
  });
  let evs = '';
  (v.events || []).forEach(function (ev) {
    evs += '<tr><td>' + escapeHtml(ev.kind) + '</td><td>' + escapeHtml(ev.message || '') + '</td><td>' + escapeHtml(ev.created_at || '') + '</td></tr>';
  });
  const canSend = v.status === 'draft';
  const canPay = ['sent', 'viewed', 'partly_paid', 'overdue'].indexOf(v.status) >= 0 && v.balance_cents > 0;
  let acts = '';
  if (canSend) acts += '<button class="btn btn-primary btn-sm" onclick="invSend(\'' + escapeHtmlAttr(v.id) + '\')">Send invoice</button> ';
  if (v.status !== 'draft' && v.status !== 'void') acts += '<button class="btn btn-secondary btn-sm" onclick="invCopyLink(\'' + escapeHtmlAttr(v.public_url) + '\')">Copy customer link</button> ';
  if (canPay) acts += '<button class="btn btn-secondary btn-sm" onclick="invTogglePayForm(\'' + escapeHtmlAttr(v.id) + '\')">Record payment (cash / cheque)</button> ';
  if (v.status === 'draft') acts += '<button class="btn btn-ghost btn-sm" onclick="invDelete(\'' + escapeHtmlAttr(v.id) + '\')">Delete draft</button> ';
  if (['sent', 'viewed', 'partly_paid', 'overdue'].indexOf(v.status) >= 0) acts += '<button class="btn btn-ghost btn-sm" onclick="invVoid(\'' + escapeHtmlAttr(v.id) + '\')">Void invoice</button>';
  return '<div class="card" style="margin-bottom:16px">' +
    '<div style="display:flex;justify-content:space-between;flex-wrap:wrap;gap:8px;align-items:center">' +
      '<h3 style="margin:0">' + escapeHtml(v.invoice_number) + ' ' + invStatusBadge(v.status) + '</h3>' +
      '<div>' + acts + '</div></div>' +
    '<div class="config-desc" style="margin-top:6px">' + escapeHtml(v.contact_name || '') + (v.contact_email ? ' · ' + escapeHtml(v.contact_email) : '') +
      ' · due ' + escapeHtml(v.due_date) + ' · customer page: ' + escapeHtml(v.public_url) + '</div>' +
    (v.deposit_cents > 0 ? '<div class="config-desc">Deposit requested: ' + escapeHtml(invMoney(v.deposit_cents, cur)) + '</div>' : '') +
    '<div id="invPayForm" style="margin-top:10px"></div>' +
    '<table class="data-table" style="margin-top:10px"><thead><tr><th>Item</th><th class="num">Qty × price</th><th class="num">Line total</th></tr></thead><tbody>' + items + '</tbody></table>' +
    '<div style="margin-top:10px;text-align:right">' +
      'Subtotal ' + escapeHtml(invMoney(v.subtotal_cents, cur)) +
      (v.discount_cents ? ' · Discount' + (v.coupon_code ? ' (' + escapeHtml(v.coupon_code) + ')' : '') + ' -' + escapeHtml(invMoney(v.discount_cents, cur)) : '') +
      (v.tax_cents ? ' · Tax ' + escapeHtml(invMoney(v.tax_cents, cur)) : '') +
      ' · <strong>Total ' + escapeHtml(invMoney(v.total_cents, cur)) + '</strong>' +
      ' · Paid ' + escapeHtml(invMoney(v.paid_cents, cur)) +
      (v.refunded_cents ? ' · Refunded ' + escapeHtml(invMoney(v.refunded_cents, cur)) : '') +
      ' · <strong>Balance ' + escapeHtml(invMoney(v.balance_cents, cur)) + '</strong></div>' +
    (v.notes ? '<div class="config-desc" style="margin-top:8px">Notes: ' + escapeHtml(v.notes) + '</div>' : '') +
    (v.terms ? '<div class="config-desc">Terms: ' + escapeHtml(v.terms) + '</div>' : '') +
    (pays ? '<h4 style="margin:14px 0 6px">Payments</h4><table class="data-table"><thead><tr><th>Kind</th><th class="num">Amount</th><th>Status</th><th>When</th><th></th></tr></thead><tbody>' + pays + '</tbody></table>' : '<p class="config-desc">No payments yet.</p>') +
    (evs ? '<h4 style="margin:14px 0 6px">Events</h4><table class="data-table"><thead><tr><th>Event</th><th>What</th><th>When</th></tr></thead><tbody>' + evs + '</tbody></table>' : '') +
    '<div style="margin-top:10px"><button class="btn btn-ghost btn-sm" onclick="invCloseDetail()">Close</button></div>' +
    '</div>';
}

function invCloseDetail() {
  const box = document.getElementById('invDetailBox');
  if (box) box.innerHTML = '';
}

function invTogglePayForm(id) {
  const box = document.getElementById('invPayForm');
  if (!box) return;
  if (box.innerHTML) { box.innerHTML = ''; return; }
  box.innerHTML = '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="invPayAmount">Amount ($)</label><input type="number" id="invPayAmount" step="0.01" min="0.01" placeholder="whole balance"></div>' +
      '<div class="form-group"><label for="invPayKind">How</label><select id="invPayKind"><option value="cash">Cash</option><option value="cheque">Cheque</option><option value="other">Other</option></select></div>' +
      '<div class="form-group"><label for="invPayNote">Note</label><input type="text" id="invPayNote" placeholder="Cheque number, etc."></div>' +
    '</div>' +
    '<button class="btn btn-primary btn-sm" onclick="invRecordPayment(\'' + escapeHtmlAttr(id) + '\')">Record payment</button>' +
    '<div id="invPayMsg" class="config-desc"></div></div>';
}

async function invRecordPayment(id) {
  const msg = document.getElementById('invPayMsg');
  const raw = ((document.getElementById('invPayAmount') || {}).value || '').trim();
  const body = { kind: (document.getElementById('invPayKind') || {}).value || 'cash',
    note: (document.getElementById('invPayNote') || {}).value || '' };
  if (raw !== '') body.amount_cents = Math.round((parseFloat(raw) || 0) * 100);
  try {
    await API.post('/invoices/' + encodeURIComponent(id) + '/payments', body);
    invLoadInvoices();
    invOpen(id);
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invSend(id) {
  try {
    await API.post('/invoices/' + encodeURIComponent(id) + '/send', {});
    invLoadInvoices();
    invOpen(id);
  } catch (e) { window.alert('Could not send it: ' + (e.message || e)); }
}

async function invVoid(id) {
  if (!confirmThen('Void this invoice? A voided invoice cannot be paid or sent again; any open card charge is cancelled.')) return;
  try {
    await API.post('/invoices/' + encodeURIComponent(id) + '/void', { reason: 'Voided by the account' });
    invLoadInvoices();
    invOpen(id);
  } catch (e) { window.alert('Could not void it: ' + (e.message || e)); }
}

async function invDelete(id) {
  if (!confirmThen('Delete this draft invoice? This cannot be undone.')) return;
  try {
    await API.del('/invoices/' + encodeURIComponent(id));
    invCloseDetail();
    invLoadInvoices();
  } catch (e) { window.alert('Could not delete it: ' + (e.message || e)); }
}

async function invRefund(invoiceId, paymentId, refundable, _cap) {
  const raw = window.prompt('Refund how much (up to ' + invMoney(refundable, 'USD') + ')? Leave the amount as shown.', (refundable / 100).toFixed(2));
  if (raw === null) return;
  const cents = Math.round((parseFloat(raw) || 0) * 100);
  const reason = window.prompt('Reason for the refund (optional):', '') || '';
  try {
    await API.post('/invoices/' + encodeURIComponent(invoiceId) + '/refund', { payment_id: paymentId, amount_cents: cents, reason: reason });
    invLoadInvoices();
    invOpen(invoiceId);
  } catch (e) { window.alert('Could not refund it: ' + (e.message || e)); }
}

// ── payment link form ──────────────────────────────────────────────────────────────────────────

function invLinkFormHtml() {
  return '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px;margin-bottom:10px">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="plLabel">Name</label><input type="text" id="plLabel" placeholder="e.g. Sponsor this placement"></div>' +
      '<div class="form-group"><label for="plProduct">Product (optional)</label><select id="plProduct" onchange="invLinkPickProduct()"><option value="">Custom</option>' +
        (INV_STATE.products || []).map(function (p) {
          return '<option value="' + escapeHtmlAttr(p.id) + '" data-price="' + (Number(p.price_cents) || 0) + '" data-name="' + escapeHtmlAttr(p.name || '') + '">' + escapeHtml(p.name || '') + '</option>';
        }).join('') + '</select></div>' +
    '</div>' +
    '<div class="form-group"><label for="plDesc">Description</label><input type="text" id="plDesc" placeholder="Shown on the checkout page"></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="plAmount">Amount ($)</label><input type="number" id="plAmount" step="0.01" min="0.01" placeholder="0.00"></div>' +
      '<div class="form-group"><label for="plSteps">Checkout steps</label><select id="plSteps"><option value="1">1 — email and pay</option><option value="2">2 — contact details, then pay</option><option value="3">3 — contact, then address, then pay</option></select></div>' +
      '<div class="form-group"><label for="plAddress">Address collection</label><select id="plAddress"><option value="off">Not asked</option><option value="optional">Optional</option><option value="required">Required</option></select></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="plExpire">Expires in (days, optional)</label><input type="number" id="plExpire" min="1"></div>' +
      '<div class="form-group"><label for="plMax">Use limit (optional)</label><input type="number" id="plMax" min="1"></div>' +
      '<div class="form-group"><label for="plUtmCampaign">Campaign (UTM)</label><input type="text" id="plUtmCampaign" placeholder="e.g. spring-sponsors"></div>' +
      '<div class="form-group"><label for="plPage">Page</label><input type="text" id="plPage" placeholder="e.g. zaarhub.com/sponsor"></div>' +
    '</div>' +
    '<button class="btn btn-primary btn-sm" onclick="invSaveLink()">Create payment link</button>' +
    '<div id="plMsg" class="config-desc"></div></div>';
}

function invLinkPickProduct() {
  const sel = document.getElementById('plProduct');
  if (!sel || !sel.value) return;
  const opt = sel.options[sel.selectedIndex];
  const label = document.getElementById('plLabel'), amount = document.getElementById('plAmount');
  if (label && !label.value) label.value = opt.getAttribute('data-name') || '';
  if (amount && !amount.value) amount.value = ((Number(opt.getAttribute('data-price')) || 0) / 100).toFixed(2);
}

async function invSaveLink() {
  const msg = document.getElementById('plMsg');
  const label = ((document.getElementById('plLabel') || {}).value || '').trim();
  const amountRaw = ((document.getElementById('plAmount') || {}).value || '').trim();
  const product_id = ((document.getElementById('plProduct') || {}).value || '');
  const body = {
    label: label || undefined,
    description: (document.getElementById('plDesc') || {}).value || '',
    product_id: product_id || undefined,
    checkout_steps: Number((document.getElementById('plSteps') || {}).value || 1),
    address_mode: (document.getElementById('plAddress') || {}).value || 'off',
    utm_campaign: (document.getElementById('plUtmCampaign') || {}).value || '',
    page_label: (document.getElementById('plPage') || {}).value || ''
  };
  if (amountRaw !== '') body.amount_cents = Math.round((parseFloat(amountRaw) || 0) * 100);
  const exp = ((document.getElementById('plExpire') || {}).value || '').trim();
  if (exp !== '') body.expires_in_days = Number(exp);
  const max = ((document.getElementById('plMax') || {}).value || '').trim();
  if (max !== '') body.max_uses = Number(max);
  try {
    const d = await API.post('/invoices/payment-links', body);
    INV_STATE.linkForm = false;
    const box = document.getElementById('invLinkFormBox');
    if (box) box.innerHTML = '';
    invLoadLinks();
    if (d && d.link) invCopyLink(d.link.public_url);
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invToggleLink(id, active) {
  try {
    await API.put('/invoices/payment-links/' + encodeURIComponent(id), { is_active: active });
    invLoadLinks();
  } catch (e) { window.alert('Could not change it: ' + (e.message || e)); }
}

async function invDeleteLink(id) {
  if (!confirmThen('Delete this payment link? A link that has taken payments can only be turned off.')) return;
  try {
    await API.del('/invoices/payment-links/' + encodeURIComponent(id));
    invLoadLinks();
  } catch (e) { window.alert('Could not delete it: ' + (e.message || e)); }
}

// ── discount codes (kanban t_c90937c7, Card 6B) ────────────────────────────────────────────────

function invCouponStateBadge(st) {
  const map = { active: ['Active', 'badge-success'], inactive: ['Switched off', 'badge-muted'], expired: ['Expired', 'badge-error'], used_up: ['Used up', 'badge-warning'] };
  const it = map[st] || [st, 'badge-muted'];
  return '<span class="badge ' + it[1] + '">' + escapeHtml(it[0]) + '</span>';
}

async function invLoadCoupons() {
  const el = document.getElementById('invCouponList');
  if (!el) return;
  try {
    const d = await API.get('/invoices/coupons');
    INV_STATE.coupons = (d && d.coupons) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read the discount codes: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.coupons.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No discount codes yet. Press <strong>+ New discount code</strong> to make the first one.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Code</th><th>Discount</th><th>Works on</th><th>Used</th><th>Per buyer</th><th>Expires</th><th>State</th><th></th></tr></thead><tbody>';
  INV_STATE.coupons.forEach(function (c) {
    const used = (c.used_count || 0) + (c.max_uses ? ' / ' + c.max_uses : '');
    h += '<tr><td><strong>' + escapeHtml(c.code) + '</strong>' + (c.description ? '<div class="config-desc" style="margin:0">' + escapeHtml(c.description) + '</div>' : '') + '</td>' +
      '<td>' + escapeHtml(c.label || '') + '</td>' +
      '<td>' + escapeHtml(c.product_name || 'Whole order') + '</td>' +
      '<td>' + escapeHtml(String(used)) + '</td>' +
      '<td>' + escapeHtml(c.max_uses_per_buyer ? String(c.max_uses_per_buyer) : 'No limit') + '</td>' +
      '<td>' + escapeHtml(c.expires_on || 'No expiry') + '</td>' +
      '<td>' + invCouponStateBadge(c.state) + '</td>' +
      '<td><a href="#" onclick="invCouponOpenForm(\'' + escapeHtmlAttr(c.id) + '\');return false">Edit</a> · ' +
      '<a href="#" onclick="invCouponToggle(\'' + escapeHtmlAttr(c.id) + '\',' + (c.is_active ? 'false' : 'true') + ');return false">' + (c.is_active ? 'Switch off' : 'Switch on') + '</a> · ' +
      '<a href="#" onclick="invCouponDelete(\'' + escapeHtmlAttr(c.id) + '\');return false">Delete</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

function invCouponOpenForm(id) {
  const c = id ? (INV_STATE.coupons || []).filter(function (x) { return x.id === id; })[0] : null;
  INV_STATE.editingCoupon = c || null;
  INV_STATE.couponForm = true;
  const box = document.getElementById('invCouponFormBox');
  if (box) box.innerHTML = invCouponFormHtml();
}

function invCouponClose() {
  INV_STATE.couponForm = false;
  INV_STATE.editingCoupon = null;
  const box = document.getElementById('invCouponFormBox');
  if (box) box.innerHTML = '';
}

function invCouponFormHtml() {
  if (!INV_STATE.couponForm) return '';
  const c = INV_STATE.editingCoupon || {};
  const isEdit = !!c.id;
  const kind = c.kind || 'percent';
  const prodOpts = '<option value="">Whole order</option>' + (INV_STATE.products || []).map(function (p) {
    return '<option value="' + escapeHtmlAttr(p.id) + '"' + (c.product_id === p.id ? ' selected' : '') + '>' + escapeHtml(p.name || '') + '</option>';
  }).join('');
  return '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px;margin-bottom:10px">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="cpCode">Code</label><input type="text" id="cpCode" placeholder="e.g. SAVE20" value="' + escapeHtmlAttr(c.code || '') + '"></div>' +
      '<div class="form-group"><label for="cpKind">Type</label><select id="cpKind"><option value="percent"' + (kind === 'percent' ? ' selected' : '') + '>Percent off</option><option value="amount"' + (kind === 'amount' ? ' selected' : '') + '>Fixed amount off</option></select></div>' +
      '<div class="form-group"><label for="cpPercent">Percent (%)</label><input type="number" id="cpPercent" step="0.01" min="1" max="99" value="' + escapeHtmlAttr(c.percent != null ? c.percent : '') + '"></div>' +
      '<div class="form-group"><label for="cpAmount">Amount off ($)</label><input type="number" id="cpAmount" step="0.01" min="0.01" value="' + escapeHtmlAttr(c.amount_cents != null ? (c.amount_cents / 100).toFixed(2) : '') + '"></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="cpProduct">Only works on</label><select id="cpProduct">' + prodOpts + '</select></div>' +
      '<div class="form-group"><label for="cpMaxUses">Total use limit</label><input type="number" id="cpMaxUses" min="1" value="' + escapeHtmlAttr(c.max_uses != null ? c.max_uses : '') + '"></div>' +
      '<div class="form-group"><label for="cpPerBuyer">Limit per buyer</label><input type="number" id="cpPerBuyer" min="1" value="' + escapeHtmlAttr(c.max_uses_per_buyer != null ? c.max_uses_per_buyer : '') + '"></div>' +
      '<div class="form-group"><label for="cpExpires">Expires on</label><input type="date" id="cpExpires" value="' + escapeHtmlAttr(c.expires_on || '') + '"></div>' +
    '</div>' +
    '<div class="form-group"><label for="cpDesc">What it is for (optional)</label><input type="text" id="cpDesc" value="' + escapeHtmlAttr(c.description || '') + '"></div>' +
    '<div style="display:flex;gap:8px;align-items:center"><button class="btn btn-primary btn-sm" onclick="invSaveCoupon()">' + (isEdit ? 'Save code' : 'Create discount code') + '</button>' +
    '<button class="btn btn-ghost btn-sm" onclick="invCouponClose()">Cancel</button></div>' +
    '<div id="cpMsg" class="config-desc"></div></div>';
}

async function invSaveCoupon() {
  const msg = document.getElementById('cpMsg');
  const code = ((document.getElementById('cpCode') || {}).value || '').trim();
  if (!code) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter a code.</span>'; return; }
  const kind = ((document.getElementById('cpKind') || {}).value || 'percent');
  const body = { code: code, kind: kind };
  if (kind === 'percent') {
    const pct = parseFloat((document.getElementById('cpPercent') || {}).value || '');
    if (isNaN(pct) || pct <= 0) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the percent off, like 20.</span>'; return; }
    body.percent = pct;
  } else {
    const amt = parseFloat((document.getElementById('cpAmount') || {}).value || '');
    if (isNaN(amt) || amt <= 0) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the amount off in dollars, like 25.</span>'; return; }
    body.amount_cents = Math.round(amt * 100);
  }
  const pid = ((document.getElementById('cpProduct') || {}).value || '');
  body.product_id = pid || null;
  const mu = parseInt((document.getElementById('cpMaxUses') || {}).value || '', 10);
  body.max_uses = isNaN(mu) ? null : mu;
  const pb = parseInt((document.getElementById('cpPerBuyer') || {}).value || '', 10);
  body.max_uses_per_buyer = isNaN(pb) ? null : pb;
  const ex = ((document.getElementById('cpExpires') || {}).value || '').trim();
  body.expires_at = ex || null;
  body.description = ((document.getElementById('cpDesc') || {}).value || '');
  try {
    if (INV_STATE.editingCoupon && INV_STATE.editingCoupon.id) {
      await API.put('/invoices/coupons/' + encodeURIComponent(INV_STATE.editingCoupon.id), body);
    } else {
      await API.post('/invoices/coupons', body);
    }
    invCouponClose();
    invLoadCoupons();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invCouponToggle(id, active) {
  try {
    await API.put('/invoices/coupons/' + encodeURIComponent(id), { is_active: active });
    invLoadCoupons();
  } catch (e) { window.alert('Could not change the code: ' + (e.message || e)); }
}

async function invCouponDelete(id) {
  if (!confirmThen('Delete this discount code? A code that has been used cannot be deleted \u2014 switch it off instead.')) return;
  try {
    await API.del('/invoices/coupons/' + encodeURIComponent(id));
    invLoadCoupons();
  } catch (e) { window.alert('Could not delete the code: ' + (e.message || e)); }
}

// ── checkout offers: order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C) ───────────

function invOfferKindBadge(kind) {
  return kind === 'bump'
    ? '<span class="badge badge-primary">Order bump</span>'
    : '<span class="badge badge-warning">One-click upsell</span>';
}

async function invLoadOffers() {
  const el = document.getElementById('invOfferList');
  if (!el) return;
  try {
    const d = await API.get('/invoices/offers');
    INV_STATE.offers = (d && d.offers) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read the checkout offers: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.offers.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No checkout offers yet. Press <strong>+ New checkout offer</strong> to add a bump or a one-click upsell to a payment link.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Offer</th><th>Type</th><th>On link</th><th>Price</th><th>State</th><th></th></tr></thead><tbody>';
  INV_STATE.offers.forEach(function (o) {
    h += '<tr><td><strong>' + escapeHtml(o.title) + '</strong>' +
        (o.description ? '<div class="config-desc" style="margin:0">' + escapeHtml(o.description) + '</div>' : '') + '</td>' +
      '<td>' + invOfferKindBadge(o.kind) + '</td>' +
      '<td>' + escapeHtml(o.link_label || '—') + '</td>' +
      '<td>' + escapeHtml(o.price_label || invMoney(o.price_cents)) + '</td>' +
      '<td>' + (o.is_active ? '<span class="badge badge-success">Live</span>' : '<span class="badge badge-muted">Switched off</span>') + '</td>' +
      '<td><a href="#" onclick="invOfferOpenForm(\'' + escapeHtmlAttr(o.id) + '\');return false">Edit</a> · ' +
      '<a href="#" onclick="invOfferToggle(\'' + escapeHtmlAttr(o.id) + '\',' + (o.is_active ? 'false' : 'true') + ');return false">' + (o.is_active ? 'Switch off' : 'Switch on') + '</a> · ' +
      '<a href="#" onclick="invOfferDelete(\'' + escapeHtmlAttr(o.id) + '\');return false">Delete</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

function invOfferOpenForm(id) {
  const o = id ? (INV_STATE.offers || []).filter(function (x) { return x.id === id; })[0] : null;
  INV_STATE.editingOffer = o || null;
  INV_STATE.offerForm = true;
  const box = document.getElementById('invOfferFormBox');
  if (box) box.innerHTML = invOfferFormHtml();
}

function invOfferClose() {
  INV_STATE.offerForm = false;
  INV_STATE.editingOffer = null;
  const box = document.getElementById('invOfferFormBox');
  if (box) box.innerHTML = '';
}

function invOfferFormHtml() {
  if (!INV_STATE.offerForm) return '';
  const o = INV_STATE.editingOffer || {};
  const isEdit = !!o.id;
  const kind = o.kind || 'bump';
  const linkOpts = (INV_STATE.links || []).map(function (l) {
    return '<option value="' + escapeHtmlAttr(l.id) + '"' + (o.payment_link_id === l.id ? ' selected' : '') + '>' +
      escapeHtml(l.label || '') + ' — ' + escapeHtml(invMoney(l.amount_cents, l.currency)) + '</option>';
  }).join('');
  const prodOpts = '<option value="">No product linked</option>' + (INV_STATE.products || []).map(function (p) {
    return '<option value="' + escapeHtmlAttr(p.id) + '"' + (o.product_id === p.id ? ' selected' : '') + '>' + escapeHtml(p.name || '') + '</option>';
  }).join('');
  return '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px;margin-bottom:10px">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="ofLink">Payment link</label><select id="ofLink"' + (isEdit ? ' disabled' : '') + '>' + linkOpts + '</select></div>' +
      '<div class="form-group"><label for="ofKind">Offered as</label><select id="ofKind"' + (isEdit ? ' disabled' : '') + '>' +
        '<option value="bump"' + (kind === 'bump' ? ' selected' : '') + '>Order bump (tick-box on the checkout)</option>' +
        '<option value="upsell"' + (kind === 'upsell' ? ' selected' : '') + '>One-click upsell (after the payment)</option>' +
      '</select></div>' +
      '<div class="form-group"><label for="ofPrice">Price ($)</label><input type="number" id="ofPrice" step="0.01" min="0.01" value="' + escapeHtmlAttr(o.price_cents != null ? (o.price_cents / 100).toFixed(2) : '') + '"></div>' +
    '</div>' +
    '<div class="form-group"><label for="ofTitle">What the buyer sees</label><input type="text" id="ofTitle" placeholder="e.g. Add the printed version" value="' + escapeHtmlAttr(o.title || '') + '"></div>' +
    '<div class="form-group"><label for="ofDesc">One line of detail (optional)</label><input type="text" id="ofDesc" value="' + escapeHtmlAttr(o.description || '') + '"></div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="ofProduct">Product it records</label><select id="ofProduct">' + prodOpts + '</select></div>' +
      '<div class="form-group"><label for="ofBtn">Button label</label><input type="text" id="ofBtn" placeholder="Yes, add it" value="' + escapeHtmlAttr(o.button_label || '') + '"></div>' +
      '<div class="form-group"><label for="ofNo">Decline label</label><input type="text" id="ofNo" placeholder="No thanks" value="' + escapeHtmlAttr(o.decline_label || '') + '"></div>' +
      '<div class="form-group"><label for="ofPos">Order</label><input type="number" id="ofPos" min="0" value="' + escapeHtmlAttr(o.position != null ? o.position : 0) + '"></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;align-items:center"><button class="btn btn-primary btn-sm" onclick="invSaveOffer()">' + (isEdit ? 'Save offer' : 'Create checkout offer') + '</button>' +
    '<button class="btn btn-ghost btn-sm" onclick="invOfferClose()">Cancel</button></div>' +
    '<div id="ofMsg" class="config-desc"></div></div>';
}

async function invSaveOffer() {
  const msg = document.getElementById('ofMsg');
  const title = ((document.getElementById('ofTitle') || {}).value || '').trim();
  if (!title) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Give the offer a name, like "Add the printed version".</span>'; return; }
  const price = parseFloat((document.getElementById('ofPrice') || {}).value || '');
  if (isNaN(price) || price <= 0) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the offer price in dollars, like 39.</span>'; return; }
  const body = {
    title: title,
    price_cents: Math.round(price * 100),
    description: ((document.getElementById('ofDesc') || {}).value || '').trim() || null,
    button_label: ((document.getElementById('ofBtn') || {}).value || '').trim() || null,
    decline_label: ((document.getElementById('ofNo') || {}).value || '').trim() || null,
    position: parseInt((document.getElementById('ofPos') || {}).value || '0', 10) || 0
  };
  const pid = ((document.getElementById('ofProduct') || {}).value || '');
  body.product_id = pid || null;
  try {
    if (INV_STATE.editingOffer && INV_STATE.editingOffer.id) {
      await API.put('/invoices/offers/' + encodeURIComponent(INV_STATE.editingOffer.id), body);
    } else {
      body.payment_link_id = ((document.getElementById('ofLink') || {}).value || '');
      body.kind = ((document.getElementById('ofKind') || {}).value || 'bump');
      if (!body.payment_link_id) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Choose the payment link the offer appears on.</span>'; return; }
      await API.post('/invoices/offers', body);
    }
    invOfferClose();
    invLoadOffers();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invOfferToggle(id, active) {
  try {
    await API.put('/invoices/offers/' + encodeURIComponent(id), { is_active: active });
    invLoadOffers();
  } catch (e) { window.alert('Could not change the offer: ' + (e.message || e)); }
}

async function invOfferDelete(id) {
  if (!confirmThen('Delete this checkout offer? An offer a buyer already saw cannot be deleted — switch it off instead.')) return;
  try {
    await API.del('/invoices/offers/' + encodeURIComponent(id));
    invLoadOffers();
  } catch (e) { window.alert('Could not delete the offer: ' + (e.message || e)); }
}


// ── affiliates, the commission ledger and payouts (kanban t_7ed58583, Card 6E) ─────────────────

function invAffMoney(c, cur) { return invMoney(c || 0, cur || 'USD'); }

async function invLoadAffiliates() {
  const el = document.getElementById('invAffList');
  const setEl = document.getElementById('invAffSettings');
  if (!el && !setEl) return;
  try {
    const d = await API.get('/invoices/affiliates');
    INV_STATE.affiliates = (d && d.affiliates) || [];
    INV_STATE.affSettings = (d && d.settings) || null;
  } catch (e) {
    if (el) el.innerHTML = '<p style="color:var(--error);margin:0">Could not read affiliates: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (setEl) {
    const st = INV_STATE.affSettings || {};
    setEl.innerHTML = '<span class="config-desc">Attribution window: <strong>' + escapeHtml(st.window_label || (st.attribution_window_days + ' days')) + '</strong> · Minimum payout: <strong>' +
      escapeHtml(st.min_payout_label || invAffMoney(st.min_payout_cents)) + '</strong> · ' +
      '<a href="#" onclick="invAffOpenSettings();return false">Change</a></span><div id="invAffSettingsBox"></div>';
  }
  if (!el) return;
  if (!INV_STATE.affiliates.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No affiliates yet. Press <strong>+ New affiliate</strong> to add a partner and get their tracked link.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Affiliate</th><th>Link</th><th>Rate</th><th>Clicks</th><th>Sales</th><th>Owed</th><th>Paid</th><th>State</th><th></th></tr></thead><tbody>';
  INV_STATE.affiliates.forEach(function (a) {
    h += '<tr><td><strong>' + escapeHtml(a.name) + '</strong>' + (a.code ? '<div class="config-desc" style="margin:0">Code ' + escapeHtml(a.code) + '</div>' : '') + '</td>' +
      '<td><a href="' + escapeHtmlAttr(a.link_url) + '" target="_blank" rel="noopener">' + escapeHtml(a.link_url) + '</a>' +
        (a.statement_url ? '<div class="config-desc" style="margin:0">Statement: <a href="' + escapeHtmlAttr(a.statement_url) + '" target="_blank" rel="noopener">open</a></div>' : '') + '</td>' +
      '<td>' + escapeHtml(a.rate_label || '') + '</td>' +
      '<td>' + escapeHtml(String(a.clicks || 0)) + '</td>' +
      '<td>' + escapeHtml(String(a.sales_count || 0)) + '</td>' +
      '<td>' + escapeHtml(invAffMoney(a.owed_cents, a.currency)) + '</td>' +
      '<td>' + escapeHtml(invAffMoney(a.paid_cents, a.currency)) + '</td>' +
      '<td>' + (a.is_active ? '<span class="badge badge-success">Live</span>' : '<span class="badge badge-muted">Switched off</span>') + '</td>' +
      '<td><a href="#" onclick="invAffOpenForm(\'' + escapeHtmlAttr(a.id) + '\');return false">Edit</a> · ' +
      '<a href="#" onclick="invAffToggle(\'' + escapeHtmlAttr(a.id) + '\',' + (a.is_active ? 'false' : 'true') + ');return false">' + (a.is_active ? 'Switch off' : 'Switch on') + '</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

function invAffOpenSettings() {
  const box = document.getElementById('invAffSettingsBox');
  if (!box) return;
  const st = INV_STATE.affSettings || {};
  box.innerHTML = '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:flex-end;margin-top:6px">' +
    '<div class="form-group"><label for="affWin">Attribution window (days)</label><input type="number" id="affWin" min="1" max="365" value="' + escapeHtmlAttr(st.attribution_window_days != null ? st.attribution_window_days : 90) + '"></div>' +
    '<div class="form-group"><label for="affMin">Minimum payout ($)</label><input type="number" id="affMin" min="0" step="0.01" value="' + escapeHtmlAttr(st.min_payout_cents != null ? (st.min_payout_cents / 100).toFixed(2) : '50.00') + '"></div>' +
    '<button class="btn btn-primary btn-sm" onclick="invSaveAffSettings()">Save</button></div><div id="affSetMsg" class="config-desc"></div>';
}

async function invSaveAffSettings() {
  const msg = document.getElementById('affSetMsg');
  const win = parseInt((document.getElementById('affWin') || {}).value || '90', 10);
  const min = parseFloat((document.getElementById('affMin') || {}).value || '0');
  try {
    await API.put('/invoices/affiliates/settings', { attribution_window_days: win, min_payout_cents: Math.round(min * 100) });
    invLoadAffiliates();
  } catch (e) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>'; }
}

function invAffOpenForm(id) {
  const a = id ? (INV_STATE.affiliates || []).filter(function (x) { return x.id === id; })[0] : null;
  INV_STATE.editingAff = a || null;
  INV_STATE.affForm = true;
  const box = document.getElementById('invAffFormBox');
  if (box) box.innerHTML = invAffFormHtml();
}

function invAffClose() {
  INV_STATE.affForm = false;
  INV_STATE.editingAff = null;
  const box = document.getElementById('invAffFormBox');
  if (box) box.innerHTML = '';
}

function invAffFormHtml() {
  if (!INV_STATE.affForm) return '';
  const a = INV_STATE.editingAff || {};
  const isEdit = !!a.id;
  const kind = a.commission_kind || 'percent';
  return '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px;margin-bottom:10px">' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="affName">Name</label><input type="text" id="affName" placeholder="e.g. Dana Rivera" value="' + escapeHtmlAttr(a.name || '') + '"></div>' +
      '<div class="form-group"><label for="affCode">Code (optional)</label><input type="text" id="affCode" placeholder="Leave empty to generate" value="' + escapeHtmlAttr(a.code || '') + '"></div>' +
      '<div class="form-group"><label for="affEmail">Email</label><input type="email" id="affEmail" placeholder="dana@example.com" value="' + escapeHtmlAttr(a.email || '') + '"></div>' +
      '<div class="form-group"><label for="affPhone">Phone</label><input type="tel" id="affPhone" value="' + escapeHtmlAttr(a.phone || '') + '"></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap">' +
      '<div class="form-group"><label for="affKind">Commission</label><select id="affKind">' +
        '<option value="percent"' + (kind === 'percent' ? ' selected' : '') + '>A percent of the money collected</option>' +
        '<option value="amount"' + (kind === 'amount' ? ' selected' : '') + '>A fixed amount per sale</option>' +
      '</select></div>' +
      '<div class="form-group"><label for="affBp">Percent (%)</label><input type="number" id="affBp" min="1" max="90" step="0.01" value="' + escapeHtmlAttr(a.commission_bp != null ? (a.commission_bp / 100) : '20') + '"></div>' +
      '<div class="form-group"><label for="affAmt">Fixed amount ($)</label><input type="number" id="affAmt" min="0.01" step="0.01" value="' + escapeHtmlAttr(a.commission_amount_cents != null ? (a.commission_amount_cents / 100).toFixed(2) : '') + '"></div>' +
      '<div class="form-group"><label for="affTarget">Where the link sends visitors (optional)</label><input type="text" id="affTarget" placeholder="https://your-site.com/page" value="' + escapeHtmlAttr(a.target_url || '') + '"></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;align-items:center"><button class="btn btn-primary btn-sm" onclick="invSaveAffiliate()">' + (isEdit ? 'Save affiliate' : 'Create affiliate') + '</button>' +
    '<button class="btn btn-ghost btn-sm" onclick="invAffClose()">Cancel</button></div>' +
    '<div id="affMsg" class="config-desc"></div></div>';
}

async function invSaveAffiliate() {
  const msg = document.getElementById('affMsg');
  const name = ((document.getElementById('affName') || {}).value || '').trim();
  if (!name) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the affiliate\u2019s name.</span>'; return; }
  const kind = ((document.getElementById('affKind') || {}).value || 'percent');
  const body = {
    name: name,
    email: ((document.getElementById('affEmail') || {}).value || '').trim() || null,
    phone: ((document.getElementById('affPhone') || {}).value || '').trim() || null,
    commission_kind: kind,
    target_url: ((document.getElementById('affTarget') || {}).value || '').trim() || null
  };
  const code = ((document.getElementById('affCode') || {}).value || '').trim();
  if (code) body.code = code;
  if (kind === 'percent') {
    const pct = parseFloat((document.getElementById('affBp') || {}).value || '');
    if (isNaN(pct) || pct <= 0 || pct > 90) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the commission percent, like 20.</span>'; return; }
    body.commission_bp = Math.round(pct * 100);
  } else {
    const amt = parseFloat((document.getElementById('affAmt') || {}).value || '');
    if (isNaN(amt) || amt <= 0) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">Enter the fixed commission in dollars, like 25.</span>'; return; }
    body.commission_amount_cents = Math.round(amt * 100);
  }
  try {
    if (INV_STATE.editingAff && INV_STATE.editingAff.id) {
      await API.put('/invoices/affiliates/' + encodeURIComponent(INV_STATE.editingAff.id), body);
    } else {
      await API.post('/invoices/affiliates', body);
    }
    invAffClose();
    invLoadAffiliates();
    invLoadPayouts();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invAffToggle(id, active) {
  try {
    await API.put('/invoices/affiliates/' + encodeURIComponent(id), { is_active: active });
    invLoadAffiliates();
  } catch (e) { window.alert('Could not change the affiliate: ' + (e.message || e)); }
}

async function invLoadCommissions() {
  const el = document.getElementById('invCommList');
  if (!el) return;
  try {
    const d = await API.get('/invoices/affiliates/commissions');
    INV_STATE.commissions = (d && d.commissions) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read the commission ledger: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.commissions.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No commissions yet. A sale through an affiliate\u2019s link appears here when its money is collected.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Date</th><th>Affiliate</th><th>Invoice</th><th>Sale collected</th><th>Rate</th><th>Commission</th><th>Reversed</th><th>Status</th><th></th></tr></thead><tbody>';
  INV_STATE.commissions.forEach(function (c) {
    const badge = c.status === 'pending' ? '<span class="badge badge-warning">Pending</span>'
      : c.status === 'approved' ? '<span class="badge badge-primary">Approved</span>'
      : c.status === 'paid' ? '<span class="badge badge-success">Paid</span>'
      : c.status === 'reversed' ? '<span class="badge badge-danger">Reversed</span>'
      : '<span class="badge badge-muted">Void</span>';
    h += '<tr><td>' + escapeHtml(String(c.created_at || '').slice(0, 10)) + '</td>' +
      '<td>' + escapeHtml(c.affiliate_name || '') + (c.affiliate_code ? ' <span class="config-desc">(' + escapeHtml(c.affiliate_code) + ')</span>' : '') + '</td>' +
      '<td>' + escapeHtml(c.invoice_number || '') + '</td>' +
      '<td>' + escapeHtml(c.sale_label || '') + '</td>' +
      '<td>' + escapeHtml(c.rate_label || '') + '</td>' +
      '<td><strong>' + escapeHtml(c.net_label || '') + '</strong></td>' +
      '<td>' + escapeHtml(c.reversed_label || invAffMoney(0, c.currency)) + '</td>' +
      '<td>' + badge + (c.reason ? '<div class="config-desc" style="margin:0">' + escapeHtml(c.reason) + '</div>' : '') + '</td>' +
      '<td>' + (c.status === 'pending' && c.net_cents > 0 ? '<a href="#" onclick="invApproveCommission(\'' + escapeHtmlAttr(c.id) + '\');return false">Approve</a>' : '') + '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

async function invApproveCommission(id) {
  try {
    await API.post('/invoices/affiliates/commissions/' + encodeURIComponent(id) + '/approve', {});
    invLoadCommissions();
    invLoadPayouts();
    invLoadAffiliates();
  } catch (e) { window.alert('Could not approve the commission: ' + (e.message || e)); }
}

async function invLoadPayouts() {
  const el = document.getElementById('invPayoutView');
  if (!el) return;
  try {
    INV_STATE.payoutView = await API.get('/invoices/affiliates/payouts');
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read the payout view: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  const pv = INV_STATE.payoutView || {};
  const list = pv.affiliates || [];
  let h = '<div class="config-desc" style="margin-bottom:6px">Owed (approved, not yet paid): <strong>' + escapeHtml((pv.totals && pv.totals.owed_label) || invAffMoney(0)) + '</strong> · Minimum payout: ' + escapeHtml(pv.threshold_label || '') + '</div>';
  if (!list.length) {
    h += '<p class="config-desc" style="margin:0">No affiliates yet.</p>';
  } else {
    h += '<table class="data-table"><thead><tr><th>Affiliate</th><th>Owed (approved)</th><th>Pending</th><th>Paid</th><th>Reference</th><th></th></tr></thead><tbody>';
    list.forEach(function (a) {
      const note = a.owed_cents > 0 && !a.can_pay ? '<div class="config-desc" style="margin:0">' + escapeHtml(a.shortfall_label || '') + ' below the minimum</div>' : '';
      h += '<tr><td><strong>' + escapeHtml(a.name || '') + '</strong> <span class="config-desc">(' + escapeHtml(a.code || '') + ')</span></td>' +
        '<td><strong>' + escapeHtml(a.owed_label || '') + '</strong>' + note + '</td>' +
        '<td>' + escapeHtml(a.pending_label || '') + '</td>' +
        '<td>' + escapeHtml(a.paid_total_label || '') + '</td>' +
        '<td>' + (a.can_pay ? '<input type="text" id="payRef_' + escapeHtmlAttr(a.affiliate_id) + '" placeholder="Bank ref / check no.">' : '<span class="config-desc">—</span>') + '</td>' +
        '<td>' + (a.can_pay ? '<button class="btn btn-primary btn-sm" onclick="invMarkPaid(\'' + escapeHtmlAttr(a.affiliate_id) + '\')">Mark paid</button>' : '') + '</td></tr>';
    });
    h += '</tbody></table>';
  }
  const pays = pv.payouts || [];
  if (pays.length) {
    h += '<h4 style="margin:14px 0 6px">Recorded payouts</h4><table class="data-table"><thead><tr><th>Date</th><th>Affiliate</th><th>Amount</th><th>Reference</th><th>Commissions</th></tr></thead><tbody>';
    pays.forEach(function (p) {
      h += '<tr><td>' + escapeHtml(String(p.paid_at || '').slice(0, 10)) + '</td><td>' + escapeHtml(p.affiliate_name || '') + '</td>' +
        '<td>' + escapeHtml(p.amount_label || '') + '</td><td>' + escapeHtml(p.reference || '') + '</td>' +
        '<td>' + escapeHtml(String(p.commission_count || 0)) + '</td></tr>';
    });
    h += '</tbody></table>';
  }
  el.innerHTML = h;
}

async function invMarkPaid(affiliateId) {
  const ref = ((document.getElementById('payRef_' + affiliateId) || {}).value || '').trim();
  if (!ref) { window.alert('Enter the payout reference \u2014 the bank transfer, check number or payment id you paid by.'); return; }
  if (!confirmThen('Record this payout as paid? Every approved commission of this affiliate becomes paid under that reference.')) return;
  try {
    await API.post('/invoices/affiliates/payouts', { affiliate_id: affiliateId, reference: ref });
    invLoadPayouts();
    invLoadCommissions();
    invLoadAffiliates();
  } catch (e) { window.alert('Could not record the payout: ' + (e.message || e)); }
}


// ── Digital delivery (kanban t_134285b1, Card 6F) ─────────────────────────────────────────────

function invDlFormHtml() {
  if (!INV_STATE.dlEditing) return '';
  const p = (INV_STATE.dlProducts || []).filter(function (x) { return x.product_id === INV_STATE.dlEditing; })[0];
  if (!p) return '';
  const files = p.files || [];
  let rows = '';
  files.forEach(function (f) {
    rows += '<tr><td>' + escapeHtml(f.title || '') + '</td>' +
      '<td>' + (f.kind === 'link' ? 'Link' : 'File') + '</td>' +
      '<td>' + escapeHtml(f.kind === 'link' ? (f.url || '') : (f.file_name || '') + (f.size_label ? ' (' + f.size_label + ')' : '')) + '</td>' +
      '<td><a href="#" onclick="invDlRemove(\'' + escapeHtmlAttr(f.id) + '\');return false">Remove</a></td></tr>';
  });
  if (!rows) rows = '<tr><td colspan="4" class="config-desc">No file or link yet — add one below.</td></tr>';
  return '<div class="bk-form" style="padding:10px;border:1px solid var(--border,#e5e7eb);border-radius:8px;margin-bottom:10px">' +
    '<div style="font-weight:600;margin-bottom:6px">' + escapeHtml(p.product_name || '') + ' <span class="config-desc">' + escapeHtml(p.price_label || '') + '</span></div>' +
    '<div style="display:flex;gap:14px;flex-wrap:wrap;align-items:center;margin-bottom:8px">' +
      '<label><input type="checkbox" id="dlEnabled"' + (p.enabled ? ' checked' : '') + '> Deliver a file or link when this product is paid</label>' +
      '<label><input type="checkbox" id="dlGate"' + (p.gate_page !== false ? ' checked' : '') + '> Require the private download page (buyer must open their link)</label>' +
    '</div>' +
    '<div class="form-group"><label for="dlNextStep">What happens next (the buyer reads this under their downloads)</label>' +
      '<input type="text" id="dlNextStep" placeholder="e.g. Check your inbox in 2 minutes for your onboarding call link." value="' + escapeHtmlAttr(p.next_step || '') + '"></div>' +
    '<div style="margin:6px 0 10px"><button class="btn btn-primary btn-sm" onclick="invDlSaveProduct()">Save delivery settings</button>' +
      '<button class="btn btn-ghost btn-sm" onclick="invDlClose()">Close</button></div>' +
    '<table class="data-table"><thead><tr><th>Name</th><th>Type</th><th>Details</th><th></th></tr></thead><tbody>' + rows + '</tbody></table>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:end;margin-top:10px">' +
      '<div class="form-group"><label for="dlFileTitle">File name shown to the buyer</label><input type="text" id="dlFileTitle" placeholder="e.g. The 30-day plan (PDF)"></div>' +
      '<div class="form-group"><label for="dlFileInput">File (max 8 MB)</label><input type="file" id="dlFileInput"></div>' +
      '<div><button class="btn btn-primary btn-sm" onclick="invDlUploadFile()">Upload file</button></div>' +
    '</div>' +
    '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:end;margin-top:8px">' +
      '<div class="form-group"><label for="dlLinkTitle">Link title shown to the buyer</label><input type="text" id="dlLinkTitle" placeholder="e.g. Open the course"></div>' +
      '<div class="form-group"><label for="dlLinkUrl">Link address (https://…)</label><input type="text" id="dlLinkUrl" placeholder="https://"></div>' +
      '<div><button class="btn btn-secondary btn-sm" onclick="invDlAddLink()">Add link</button></div>' +
    '</div>' +
    '<div id="dlMsg" class="config-desc"></div></div>';
}

function invDlOpen(productId) {
  INV_STATE.dlEditing = productId;
  const box = document.getElementById('invDlFormBox');
  if (box) box.innerHTML = invDlFormHtml();
}

function invDlClose() {
  INV_STATE.dlEditing = null;
  const box = document.getElementById('invDlFormBox');
  if (box) box.innerHTML = '';
}

async function invLoadDeliverables() {
  const el = document.getElementById('invDlProducts');
  if (!el) return;
  try {
    const d = await API.get('/invoices/deliverables');
    INV_STATE.dlProducts = (d && d.products) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read product deliverables: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (INV_STATE.dlEditing) {
    const box = document.getElementById('invDlFormBox');
    if (box) box.innerHTML = invDlFormHtml();
  }
  if (!INV_STATE.dlProducts.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No products yet — add a product first (Sales → Products).</p>';
    return;
  }
  const configured = INV_STATE.dlProducts.filter(function (p) { return p.configured; });
  const others = INV_STATE.dlProducts.filter(function (p) { return !p.configured; });
  let h = '';
  if (others.length) {
    h += '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:end;margin-bottom:10px">' +
      '<div class="form-group"><label for="dlPick">Give another product a digital deliverable</label><select id="dlPick">' +
      others.map(function (p) { return '<option value="' + escapeHtmlAttr(p.product_id) + '">' + escapeHtml(p.product_name || '') + ' — ' + escapeHtml(p.price_label || '') + '</option>'; }).join('') +
      '</select></div><div><button class="btn btn-primary btn-sm" onclick="invDlOpen((document.getElementById(\'dlPick\') || {}).value)">Set up this product</button></div></div>';
  }
  if (!configured.length) {
    h += '<p class="config-desc" style="margin:0">No product has a digital deliverable yet. Pick one above to set it up.</p>';
    el.innerHTML = h;
    return;
  }
  h += '<table class="data-table"><thead><tr><th>Product</th><th>Price</th><th>Digital delivery</th><th>Files</th><th></th></tr></thead><tbody>';
  configured.forEach(function (p) {
    const state = p.enabled ? '<span class="badge badge-success">On</span>' + (p.gate_page ? ' <span class="config-desc">private page</span>' : ' <span class="config-desc">also on thank-you page</span>')
      : '<span class="badge badge-muted">Off</span>';
    h += '<tr><td><strong>' + escapeHtml(p.product_name || '') + '</strong></td>' +
      '<td>' + escapeHtml(p.price_label || '') + '</td>' +
      '<td>' + state + '</td>' +
      '<td>' + ((p.files || []).length) + '</td>' +
      '<td><a href="#" onclick="invDlOpen(\'' + escapeHtmlAttr(p.product_id) + '\');return false">Edit</a></td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

async function invDlSaveProduct() {
  const pid = INV_STATE.dlEditing;
  if (!pid) return;
  const msg = document.getElementById('dlMsg');
  const body = {
    enabled: !!(document.getElementById('dlEnabled') || {}).checked,
    gate_page: !!(document.getElementById('dlGate') || {}).checked,
    next_step: ((document.getElementById('dlNextStep') || {}).value || '').trim() || null
  };
  try {
    await API.put('/invoices/deliverables/' + encodeURIComponent(pid), body);
    await invLoadDeliverables();
    if (msg) msg.textContent = 'Delivery settings saved.';
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invDlUploadFile() {
  const pid = INV_STATE.dlEditing;
  if (!pid) return;
  const msg = document.getElementById('dlMsg');
  const inp = document.getElementById('dlFileInput');
  const file = inp && inp.files && inp.files[0];
  if (!file) { if (msg) msg.textContent = 'Choose a file first.'; return; }
  if (file.size > 8 * 1024 * 1024) { if (msg) msg.innerHTML = '<span style="color:var(--danger)">That file is larger than 8 MB — the most a single deliverable may weigh.</span>'; return; }
  if (msg) msg.textContent = 'Uploading…';
  try {
    const b64 = await new Promise(function (resolve, reject) {
      const fr = new FileReader();
      fr.onload = function () { resolve(String(fr.result || '')); };
      fr.onerror = function () { reject(new Error('Could not read the file.')); };
      fr.readAsDataURL(file);
    });
    const title = ((document.getElementById('dlFileTitle') || {}).value || '').trim() || file.name;
    await API.post('/invoices/deliverables/' + encodeURIComponent(pid) + '/files',
      { title: title, file_name: file.name, content_type: file.type || 'application/octet-stream', data_base64: b64 });
    await invLoadDeliverables();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invDlAddLink() {
  const pid = INV_STATE.dlEditing;
  if (!pid) return;
  const msg = document.getElementById('dlMsg');
  const url = ((document.getElementById('dlLinkUrl') || {}).value || '').trim();
  const title = ((document.getElementById('dlLinkTitle') || {}).value || '').trim();
  if (!url) { if (msg) msg.textContent = 'Enter the link address (https://…).'; return; }
  try {
    await API.post('/invoices/deliverables/' + encodeURIComponent(pid) + '/links', { title: title || url, url: url });
    await invLoadDeliverables();
  } catch (e) {
    if (msg) msg.innerHTML = '<span style="color:var(--danger)">' + escapeHtml(e.message || String(e)) + '</span>';
  }
}

async function invDlRemove(fileId) {
  if (!confirmThen('Remove this from the product\u2019s delivery? Buyers who already paid will no longer see it on their page.')) return;
  try {
    await API.del('/invoices/deliverables/files/' + encodeURIComponent(fileId));
    await invLoadDeliverables();
  } catch (e) { window.alert('Could not remove it: ' + (e.message || e)); }
}

async function invLoadDeliveries() {
  const el = document.getElementById('invDlList');
  if (!el) return;
  try {
    const d = await API.get('/invoices/deliveries');
    INV_STATE.dlDeliveries = (d && d.deliveries) || [];
  } catch (e) {
    el.innerHTML = '<p style="color:var(--error);margin:0">Could not read digital deliveries: ' + escapeHtml(e.message || String(e)) + '</p>';
    return;
  }
  if (!INV_STATE.dlDeliveries.length) {
    el.innerHTML = '<p class="config-desc" style="margin:0">No digital deliveries yet. A paid purchase of a product with a deliverable appears here.</p>';
    return;
  }
  let h = '<table class="data-table"><thead><tr><th>Date</th><th>Buyer</th><th>Invoice</th><th>Products</th><th>Paid</th><th>Opened</th><th>Access</th><th></th></tr></thead><tbody>';
  INV_STATE.dlDeliveries.forEach(function (x) {
    const badge = x.live ? '<span class="badge badge-success">Active</span>'
      : (x.status === 'revoked' ? '<span class="badge badge-danger">Revoked</span>' : '<span class="badge badge-muted">' + escapeHtml(x.status || '') + '</span>');
    const acts = [];
    if (x.status === 'active') acts.push('<a href="#" onclick="invDlRevoke(\'' + escapeHtmlAttr(x.id) + '\');return false">Revoke</a>');
    if (x.status === 'revoked' && x.invoice_status === 'paid') acts.push('<a href="#" onclick="invDlRestore(\'' + escapeHtmlAttr(x.id) + '\');return false">Restore</a>');
    if (x.status === 'active') acts.push('<a href="#" onclick="invDlResend(\'' + escapeHtmlAttr(x.id) + '\');return false">Resend receipt</a>');
    acts.push('<a href="' + escapeHtmlAttr(x.page_path || '') + '" target="_blank" rel="noopener">Open page</a>');
    h += '<tr><td>' + escapeHtml(String(x.created_at || '').slice(0, 10)) + '</td>' +
      '<td>' + escapeHtml(x.buyer_name || '') + (x.buyer_email ? '<div class="config-desc" style="margin:0">' + escapeHtml(x.buyer_email) + '</div>' : '') + '</td>' +
      '<td>' + escapeHtml(x.invoice_number || '') + '</td>' +
      '<td>' + escapeHtml(x.products || '') + '</td>' +
      '<td>' + escapeHtml(x.paid_label || '') + '</td>' +
      '<td>' + escapeHtml(String(x.downloads || 0)) + '</td>' +
      '<td>' + badge + (x.revoked_reason ? '<div class="config-desc" style="margin:0">' + escapeHtml(x.revoked_reason) + '</div>' : '') + '</td>' +
      '<td>' + acts.join(' · ') + '</td></tr>';
  });
  h += '</tbody></table>';
  el.innerHTML = h;
}

async function invDlRevoke(id) {
  if (!confirmThen('Revoke this purchase\u2019s download access? The buyer\u2019s page and every file link stop working at once.')) return;
  try {
    await API.post('/invoices/deliveries/' + encodeURIComponent(id) + '/revoke', { reason: 'Revoked by the seller' });
    invLoadDeliveries();
  } catch (e) { window.alert('Could not revoke the access: ' + (e.message || e)); }
}

async function invDlRestore(id) {
  try {
    await API.post('/invoices/deliveries/' + encodeURIComponent(id) + '/restore', {});
    invLoadDeliveries();
  } catch (e) { window.alert('Could not restore the access: ' + (e.message || e)); }
}

async function invDlResend(id) {
  try {
    const r = await API.post('/invoices/deliveries/' + encodeURIComponent(id) + '/resend', {});
    window.alert((r && r.detail) || 'Receipt sent.');
  } catch (e) { window.alert('Could not resend the receipt: ' + (e.message || e)); }
}
