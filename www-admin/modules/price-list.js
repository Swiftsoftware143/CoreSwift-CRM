/* CoreSwift ADMIN console module: price-list
 *
 * The price list, from the operator's side. Until now the console could only READ plans:
 * there was no screen anywhere in either console that created a plan, changed a price,
 * renamed a tier, took a tier off sale or retired one — `GET /billing/plans?include_inactive=1`
 * listed the off-sale rows for the platform admin and NOTHING could switch them, so the $1
 * Inbox plan was "switchable only by SQL" (the note on that read says so). The backend has
 * carried POST / PATCH / DELETE /billing/plans since 2026-11-27; this is the screen that uses it.
 *
 * Rules this screen keeps:
 *  - EVERY row is listed, off-sale ones included and badged, because an operator who cannot see
 *    a tier cannot decide about it.
 *  - A plan's `features` is an OBJECT of limits (max_users, pipelines, ai_enabled …) that the
 *    gates read, never a bullet list — so it is edited as `key = value` lines and written back as
 *    an object. An unreadable line is refused before anything is sent (a silent drop is how a
 *    limit vanishes while the screen says saved).
 *  - DELETE is offered but never trusted: the server refuses a plan that is in use, and the
 *    screen prints that refusal and points at "take it off sale", which is the action that
 *    stops new buyers without touching anyone's workspace.
 *  - A new plan can be created OFF SALE (and out of the public price list) — a tier is drafted
 *    before it is sold, it must never appear to visitors the moment it is saved.
 */

TAB_RENDERERS['price-list'] = () => pageHeader(
  'Price List',
  'What each tier costs, what it includes, and whether visitors can buy it',
  '<button class="btn btn-primary btn-sm" onclick="plNew()">+ New plan</button>') +
  '<div id="plBody"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the price list…</div></div>';

TAB_LOADERS['price-list'] = async () => { await plLoad(); };

var PL_ROWS = [];

function plMoney(v) {
  var n = Number(v || 0);
  return n > 0 ? '$' + n.toFixed(2) : 'Free';
}

function plFeatureSummary(f) {
  if (!f || typeof f !== 'object') return '—';
  var keys = Object.keys(f);
  if (!keys.length) return '—';
  var bits = keys.filter(function (k) { return f[k] === true; }).slice(0, 3);
  var nums = keys.filter(function (k) { return typeof f[k] === 'number' && f[k] > 0; })
    .map(function (k) { return k.replace(/_/g, ' ') + ' ' + f[k]; }).slice(0, 3);
  var out = nums.concat(bits).slice(0, 4);
  return escapeHtml(out.join(' · ') || keys.length + ' limits');
}

async function plLoad() {
  var box = document.getElementById('plBody');
  try {
    var d = await API.get('/billing/plans?include_inactive=1&per_page=200');
    PL_ROWS = (d && d.plans) || (Array.isArray(d) ? d : []);
  } catch (e) {
    box.innerHTML = '<div class="card"><div class="card-body"><p>' +
      escapeHtml(planGateText(e)) + '</p></div></div>';
    return;
  }
  var rows = PL_ROWS.map(function (p) {
    var on = p.is_active !== false;
    return '<tr data-plan-row="' + escapeHtml(String(p.slug)) + '">' +
      '<td><strong>' + escapeHtml(p.name) + '</strong><div style="font-size:12px;color:var(--text-muted)">' +
        escapeHtml(p.slug) + '</div></td>' +
      '<td>' + plMoney(p.price_monthly) + '</td>' +
      '<td>' + plMoney(p.price_yearly) + '</td>' +
      '<td>' + (on ? '<span class="badge badge-success">On sale</span>'
                   : '<span class="badge badge-warning">Off sale</span>') + '</td>' +
      '<td style="font-size:13px">' + plFeatureSummary(p.features) + '</td>' +
      '<td>' +
        '<button class="btn btn-secondary btn-sm" onclick="plEdit(\'' + escapeHtml(String(p.id)) + '\')">Edit</button> ' +
        '<button class="btn btn-danger btn-sm" onclick="plDelete(\'' + escapeHtml(String(p.id)) + '\')">Delete</button>' +
      '</td></tr>';
  }).join('');
  box.innerHTML =
    '<div class="card"><div class="card-body" style="padding:0">' +
    '<table class="table"><thead><tr><th>Plan</th><th>Monthly</th><th>Yearly</th>' +
    '<th>State</th><th>Limits</th><th style="width:170px">Actions</th></tr></thead>' +
    '<tbody>' + (rows || '<tr><td colspan="6">No plans on this install.</td></tr>') + '</tbody></table>' +
    '</div></div>' +
    '<p style="color:var(--text-secondary);font-size:13px;margin-top:10px">A plan taken off sale stops ' +
    'appearing to visitors and stops new buyers, and the workspaces already on it keep every limit ' +
    'they hold. Delete is for a tier nobody is on.</p>' +
    '<div id="plForm"></div>';
}

function plFormHtml(p) {
  var isNew = !p;
  p = p || { name: '', slug: '', description: '', price_monthly: 0, price_yearly: 0,
             is_active: false, sort_order: 0, price_type: 'recurring', billing_interval: 'month' };
  var featText = '';
  if (p.features && typeof p.features === 'object') {
    featText = Object.keys(p.features).map(function (k) {
      var v = p.features[k];
      return k + ' = ' + (v === true ? 'true' : v === false ? 'false' : v);
    }).join('\n');
  }
  var type = (p.price_type || 'recurring');
  var interval = (p.billing_interval || 'month');
  return '<div class="card" style="margin-top:16px"><div class="card-header">' +
    (isNew ? 'New plan' : 'Edit ' + escapeHtml(p.name)) + '</div><div class="card-body">' +
    '<div class="form-row"><label>Name<input id="plName" class="input" value="' + escapeHtml(p.name) + '"></label>' +
    (isNew ? '<label>Slug (address-safe, never reused)<input id="plSlug" class="input" value=""></label>' : '') +
    '<label>Monthly price<input id="plMonthly" class="input" type="number" step="0.01" min="0" value="' + Number(p.price_monthly || 0) + '"></label>' +
    '<label>Yearly price<input id="plYearly" class="input" type="number" step="0.01" min="0" value="' + Number(p.price_yearly || 0) + '"></label>' +
    '</div>' +
    '<div class="form-row">' +
    (isNew ? '<label>Charges<select id="plType" class="input">' +
      '<option value="recurring"' + (type === 'recurring' ? ' selected' : '') + '>Subscription</option>' +
      '<option value="one_time"' + (type === 'one_time' ? ' selected' : '') + '>One-time</option></select></label>' +
      '<label>Interval<select id="plInterval" class="input">' +
      ['month', 'year'].map(function (o) { return '<option value="' + o + '"' + (interval === o ? ' selected' : '') + '>' + o + '</option>'; }).join('') +
      '</select></label>' : '') +
    '<label>Order on the price list<input id="plSort" class="input" type="number" step="1" value="' + Number(p.sort_order || 0) + '"></label>' +
    '<label style="flex-direction:row;align-items:center;gap:8px"><input id="plActive" type="checkbox"' +
      (p.is_active ? ' checked' : '') + '> On sale (visible to visitors)</label>' +
    '</div>' +
    '<label>Description<input id="plDesc" class="input" value="' + escapeHtml(p.description || '') + '"></label>' +
    '<label style="margin-top:10px">Limits, one per line as key = value' +
    '<textarea id="plFeatures" class="input" rows="8" style="font-family:monospace">' + escapeHtml(featText) + '</textarea></label>' +
    '<p style="font-size:12px;color:var(--text-secondary);margin:6px 0 0">These are the numbers the app ' +
    'enforces (contacts, users, pipelines, ai_enabled). true / false / a number / a word are kept as typed.</p>' +
    '<div id="plErr" style="color:#dc2626;font-size:13px;margin-top:8px"></div>' +
    '<div style="display:flex;gap:10px;margin-top:12px">' +
    '<button class="btn btn-primary" onclick="plSave(' + (isNew ? 'null' : '\'' + escapeHtml(String(p.id)) + '\'') + ')">' +
      (isNew ? 'Create plan' : 'Save changes') + '</button>' +
    '<button class="btn btn-secondary" onclick="document.getElementById(\'plForm\').innerHTML=\'\'">Cancel</button>' +
    '</div></div></div>';
}

function plNew() {
  document.getElementById('plForm').innerHTML = plFormHtml(null);
  var n = document.getElementById('plName'); if (n) n.focus();
}

function plEdit(id) {
  var p = PL_ROWS.find(function (x) { return String(x.id) === String(id); });
  if (!p) { toast('That plan is no longer in the list — reloading', 'error'); plLoad(); return; }
  document.getElementById('plForm').innerHTML = plFormHtml(p);
  document.getElementById('plForm').scrollIntoView({ behavior: 'smooth', block: 'start' });
}

function plParseFeatures(text) {
  var out = {};
  var lines = String(text || '').split('\n');
  for (var i = 0; i < lines.length; i++) {
    var line = lines[i].trim();
    if (!line) continue;
    var m = line.match(/^([A-Za-z0-9_]+)\s*=\s*(.*)$/);
    if (!m) throw new Error('Line ' + (i + 1) + ' is not "key = value": ' + line);
    var k = m[1].toLowerCase();
    var v = m[2].trim();
    if (v === 'true') out[k] = true;
    else if (v === 'false') out[k] = false;
    else if (v !== '' && !isNaN(Number(v))) out[k] = Number(v);
    else if (v === '') throw new Error('Line ' + (i + 1) + ' names ' + k + ' with no value.');
    else out[k] = v;
  }
  return out;
}

async function plSave(id) {
  var err = document.getElementById('plErr');
  err.textContent = '';
  var body = {
    name: document.getElementById('plName').value.trim(),
    description: document.getElementById('plDesc').value.trim(),
    price_monthly: Number(document.getElementById('plMonthly').value || 0),
    price_yearly: Number(document.getElementById('plYearly').value || 0),
    is_active: !!document.getElementById('plActive').checked,
    sort_order: Math.trunc(Number(document.getElementById('plSort').value || 0))
  };
  try {
    body.features = plParseFeatures(document.getElementById('plFeatures').value);
  } catch (e) {
    err.textContent = e.message;
    return;
  }
  if (!body.name) { err.textContent = 'A plan needs a name.'; return; }
  if (!id) {
    body.slug = (document.getElementById('plSlug').value || '').trim().toLowerCase();
    if (!/^[a-z0-9][a-z0-9_-]{1,40}$/.test(body.slug)) {
      err.textContent = 'The slug needs lowercase letters, digits, - or _ (2-41 characters).';
      return;
    }
    var t = document.getElementById('plType');
    body.price_type = t ? t.value : 'recurring';
    if (body.price_type === 'recurring') {
      body.billing_interval = (document.getElementById('plInterval') || {}).value || 'month';
    }
  }
  try {
    if (id) {
      await API.patch('/billing/plans/' + id, body);
      toast('Saved: ' + body.name, 'success');
    } else {
      await API.post('/billing/plans', body);
      toast('Created: ' + body.name + (body.is_active ? ' (on sale)' : ' (off sale — visitors cannot see it yet)'), 'success');
    }
    document.getElementById('plForm').innerHTML = '';
    await plLoad();
  } catch (e) {
    err.textContent = planGateText(e);
  }
}

async function plDelete(id) {
  var p = PL_ROWS.find(function (x) { return String(x.id) === String(id); });
  var name = p ? p.name : 'this plan';
  if (!confirm('Delete ' + name + ' for good? A plan anyone is on cannot be deleted — take it off sale instead.')) return;
  try {
    await API.del('/billing/plans/' + id);
    toast('Deleted: ' + name, 'success');
    await plLoad();
  } catch (e) {
    var msg = planGateText(e);
    toast(msg, 'error');
    var box = document.getElementById('plForm');
    if (box) box.innerHTML = '<div class="card" style="margin-top:16px"><div class="card-body">' +
      '<p><strong>' + escapeHtml(name) + ' was not deleted.</strong> ' + escapeHtml(msg) + '</p>' +
      '<p style="font-size:13px;color:var(--text-secondary)">If a workspace is on this plan, taking it off ' +
      'sale stops new buyers and leaves those workspaces untouched. That is the safe action.</p></div></div>';
  }
}
