/* CoreSwift ADMIN console module: tracked-links
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); this file owns the
 * Tracked Links screen: the list, the per-link editor, and the click numbers.
 *
 * KANBAN t_8c8bdba2 (David, 2026-12-08): a link can now APPLY A TAG when it is clicked. Every link
 * in an email, broadcast, signature (the PS marketing line included) and automation message is
 * rewritten per recipient into a signed redirect, so a click is both attribution and a behavioural
 * trigger. This screen is the editor for those links:
 *
 *   SOURCE OF TRUTH: GET /api/tracked-links answers
 *     {"links":[{id, tenant_id, slug, target_url, label, link_kind, created_at, click_count,
 *                last_clicked_at, tags:[{id,name,color}]}]}
 *   POST /api/tracked-links  {target_url, label?, link_kind?, tag_ids?[]}
 *   PUT  /api/tracked-links/:id {target_url?, label?, link_kind?, tag_ids?[]}
 *   DELETE /api/tracked-links/:id
 *
 * A destination is ONE row: re-saving the same URL updates it and its tag set instead of splitting
 * the click count. `tag_ids: []` means "count the click, tag nobody" (still tracked, still attributed).
 */
var TL_EDITING = null;   // null = creating; otherwise the id being edited
var TL_KIND = 'custom';  // interest | visited | offer | custom

function tlAbsUrl(v) {
  const s = String(v == null ? '' : v).trim();
  if (!s) return '';
  if (/^https?:\/\//i.test(s)) return s;                  // already absolute: leave it alone
  const origin = (window.location && window.location.origin) || '';
  return origin + (s.charAt(0) === '/' ? s : '/track/' + encodeURIComponent(s));
}

// Copy-to-clipboard. navigator.clipboard needs a secure context; the readonly input / rendered text
// next to every Copy control keeps the URL selectable when it is unavailable.
function tlCopyUrl(text, btn) {
  const s = String(text == null ? '' : text);
  const done = function () {
    if (btn) { const t = btn.textContent; btn.textContent = 'Copied'; setTimeout(function () { btn.textContent = t; }, 1500); }
    toast('Copied: ' + s, 'success');
  };
  const fallback = function () {
    const ta = document.createElement('textarea');
    ta.value = s;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.top = '-1000px';
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand('copy'); } catch (e) { ok = false; }
    document.body.removeChild(ta);
    return ok;
  };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(s).then(done, function () {
      if (fallback()) { done(); } else { toast('Could not copy - the URL is: ' + s, 'error'); }
    });
  } else if (fallback()) { done(); }
  else { toast('Could not copy - the URL is: ' + s, 'error'); }
}

// Create success state: the URL stays on screen until the admin dismisses it.
function tlShowCreatedLink(abs, target) {
  if (!abs) {
    closeModal();
    toast('Tracked link created, but the route returned no slug to build a URL from', 'error');
    return;
  }
  showModal('Tracked Link Ready',
    '<div class="form-group"><label>Share URL (tracks anybody who uses it)</label>' +
      '<div style="display:flex;gap:8px;align-items:center">' +
        '<input type="text" id="tlCreatedUrl" readonly value="' + escapeHtmlAttr(abs) + '" style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" data-url="' + escapeHtmlAttr(abs) + '"' +
        ' onclick="tlCopyUrl(this.getAttribute(\'data-url\'), this)">Copy</button>' +
      '</div>' +
      '<span class="form-hint">Links inside emails are tracked per recipient automatically - this share URL is for places you post by hand.</span></div>' +
    '<div class="form-group"><label>Destination</label>' +
      '<div style="font-size:13px;color:var(--text-secondary)">' + escapeHtml(String(target == null ? '' : target)) + '</div></div>',
    '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
}

function tlTagBadges(l) {
  const tags = Array.isArray(l.tags) ? l.tags : [];
  if (!tags.length) return '<span style="color:var(--text-muted)">counts only</span>';
  return tags.map(function (t) {
    return '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff">' +
      escapeHtml(t.name) + '</span>';
  }).join(' ');
}

function tlKindLabel(k) {
  const map = { interest: 'Interest', visited: 'Visited', offer: 'Clicked offer', custom: 'Link' };
  return map[String(k || 'custom')] || 'Link';
}

async function loadTrackedLinksTab() {
  const el = document.getElementById('trackedLinksTable');
  if (!el) return;
  try {
    const links = famList(await API.get('/tracked-links'), 'links');
    const rows = links.map(function (l) {
      const slug = String(l.slug || '');
      const abs = tlAbsUrl(slug);
      const clicks = (typeof l.click_count === 'number' && isFinite(l.click_count)) ? String(l.click_count) : '0';
      const last = l.last_clicked_at ? new Date(l.last_clicked_at).toLocaleString() : '—';
      return [
        '<div style="font-weight:600">' + escapeHtml(String(l.label || l.target_url || 'Link')) + '</div>' +
          '<div style="font-size:11px;color:var(--text-muted)">' + escapeHtml(tlKindLabel(l.link_kind)) + '</div>',
        (l.target_url
          ? '<a href="' + escapeHtmlAttr(String(l.target_url)) + '" target="_blank" rel="noopener">' + escapeHtml(String(l.target_url)) + '</a>'
          : '—') +
          (abs
            ? '<div style="font-size:11px;color:var(--text-muted)">share URL ' +
              '<button class="btn btn-ghost btn-xs" data-url="' + escapeHtmlAttr(abs) + '"' +
              ' onclick="tlCopyUrl(this.getAttribute(\'data-url\'), this)" title="Copy the hand-share URL">copy</button></div>'
            : ''),
        tlTagBadges(l),
        '<span title="clicks recorded">' + clicks + '</span>',
        last,
        '<button class="btn btn-ghost btn-xs" onclick="tlEditLink(\'' + escapeHtmlAttr(String(l.id)) + '\')">Edit</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="tlDeleteLink(\'' + escapeHtmlAttr(String(l.id)) + '\')">Delete</button>'
      ];
    });
    el.innerHTML = card('Tracked Links (' + links.length + ')',
      dataTable(['Link', 'Destination', 'On click applies', 'Clicks', 'Last click', 'Actions'], rows,
        'No tracked links yet. Links inside your emails are tracked automatically; add one here to choose a tag a click should apply.'), '');
  } catch (e) {
    el.innerHTML = card('Tracked Links', (e && e.planGate)
      ? '<div class="empty-state"><div class="empty-icon">🔒</div>' +
        '<h3>Tracked Links is not included in this plan</h3>' +
        '<p>' + escapeHtml(e.planMessage || 'Tracked Links is not available on your current plan. Upgrade to access it.') +
        ' This module may be switched off on your plan — check <strong>Features &amp; Plans</strong>.</p>' +
        '<button class="btn btn-secondary" onclick="openUpgradeModal()">View Plans</button></div>'
      : '<p style="color:var(--text-secondary)">' + escapeHtml('We could not load your tracked links just now. Nothing was changed - reload the page to try again.') + '</p>');
  }
}

// The suggestion chips: each one names the kind of link and prefixes the label, so a customer gets
// the product's default vocabulary without inventing it. "Interest: MissedCall Responder".
function tlKindPick(kind) {
  TL_KIND = kind;
  const label = document.getElementById('tlLabel');
  const prefixes = { interest: 'Interest: ', visited: 'Visited: ', offer: 'Clicked: ', custom: '' };
  if (label) {
    if (!label.value.trim() || /^(Interest|Visited|Clicked):\s*$/.test(label.value)) {
      label.value = prefixes[kind] || '';
    }
    label.focus();
  }
  ['interest', 'visited', 'offer', 'custom'].forEach(function (k) {
    const b = document.getElementById('tlKind_' + k);
    if (b) b.className = 'btn btn-sm ' + (k === kind ? 'btn-primary' : 'btn-secondary');
  });
}

function tlTagCheckboxes(tags, selected) {
  const chosen = selected || [];
  if (!tags.length) return '<div style="color:var(--text-muted);font-size:13px">No tags yet — create one below.</div>';
  return tags.map(function (t) {
    const on = chosen.indexOf(String(t.id)) >= 0 ? ' checked' : '';
    return '<label style="display:flex;align-items:center;gap:8px;padding:3px 0;font-weight:400">' +
      '<input type="checkbox" class="tlTagCb" value="' + escapeHtmlAttr(String(t.id)) + '"' + on + '>' +
      '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff">' + escapeHtml(t.name) + '</span>' +
      '</label>';
  }).join('');
}

async function tlFillTags(selected) {
  const box = document.getElementById('tlTags');
  if (!box) return;
  try {
    const tags = famList(await API.get('/tags'), 'tags').filter(function (t) { return t.is_active !== false; });
    box.innerHTML = tlTagCheckboxes(tags, selected);
  } catch (e) {
    box.innerHTML = '<div style="color:var(--text-secondary);font-size:13px">Could not load tags: ' + escapeHtml(String(e.message)) + '</div>';
  }
}

async function showAddLinkModal() {
  TL_EDITING = null;
  TL_KIND = 'custom';
  showModal('Tracked Link',
    '<div class="form-group"><label>What is this link?</label>' +
      '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<button type="button" id="tlKind_interest" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'interest\')">Interest in a product</button>' +
        '<button type="button" id="tlKind_visited" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'visited\')">Visited a page</button>' +
        '<button type="button" id="tlKind_offer" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'offer\')">Clicked an offer</button>' +
        '<button type="button" id="tlKind_custom" class="btn btn-sm btn-primary" onclick="tlKindPick(\'custom\')">Something else</button>' +
      '</div></div>' +
    '<div class="form-group"><label for="tlLabel">Label</label>' +
      '<input type="text" id="tlLabel" maxlength="120" placeholder="Interest: MissedCall Responder">' +
      '<span class="form-hint">Shown in the click log. The suggestions above fill the prefix for you.</span></div>' +
    '<div class="form-group"><label for="tlUrl">Destination URL</label>' +
      '<input type="url" id="tlUrl" placeholder="https://example.com/offer"></div>' +
    '<div class="form-group"><label>On click, apply tag(s)</label>' +
      '<div id="tlTags" style="max-height:170px;overflow:auto"><div style="color:var(--text-muted);font-size:13px">Loading tags...</div></div>' +
      '<div style="display:flex;gap:6px;margin-top:8px">' +
        '<input type="text" id="tlNewTag" placeholder="Or create a tag, e.g. Interest: MissedCall Responder" style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" type="button" onclick="tlNewTag()">Create</button>' +
      '</div>' +
      '<span class="form-hint">None ticked = the click is counted but tags nobody.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tlSaveLink()">Save link</button>');
  await tlFillTags([]);
}

async function tlEditLink(id) {
  TL_EDITING = id;
  TL_KIND = 'custom';
  let l = null;
  try {
    const links = famList(await API.get('/tracked-links'), 'links');
    l = links.filter(function (x) { return String(x.id) === String(id); })[0] || null;
  } catch (e) { toast('Could not load that link: ' + e.message, 'error'); return; }
  if (!l) { toast('That link is no longer on this account', 'error'); return; }
  TL_KIND = l.link_kind || 'custom';
  const selected = (Array.isArray(l.tags) ? l.tags : []).map(function (t) { return String(t.id); });
  showModal('Edit Tracked Link',
    '<div class="form-group"><label>What is this link?</label>' +
      '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<button type="button" id="tlKind_interest" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'interest\')">Interest in a product</button>' +
        '<button type="button" id="tlKind_visited" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'visited\')">Visited a page</button>' +
        '<button type="button" id="tlKind_offer" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'offer\')">Clicked an offer</button>' +
        '<button type="button" id="tlKind_custom" class="btn btn-sm btn-secondary" onclick="tlKindPick(\'custom\')">Something else</button>' +
      '</div></div>' +
    '<div class="form-group"><label for="tlLabel">Label</label>' +
      '<input type="text" id="tlLabel" maxlength="120" value="' + escapeHtmlAttr(String(l.label || '')) + '"></div>' +
    '<div class="form-group"><label for="tlUrl">Destination URL</label>' +
      '<input type="url" id="tlUrl" value="' + escapeHtmlAttr(String(l.target_url || '')) + '"></div>' +
    '<div class="form-group"><label>On click, apply tag(s)</label>' +
      '<div id="tlTags" style="max-height:170px;overflow:auto"><div style="color:var(--text-muted);font-size:13px">Loading tags...</div></div>' +
      '<div style="display:flex;gap:6px;margin-top:8px">' +
        '<input type="text" id="tlNewTag" placeholder="Or create a tag" style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" type="button" onclick="tlNewTag()">Create</button>' +
      '</div>' +
      '<span class="form-hint">None ticked = the click is counted but tags nobody.</span></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tlSaveLink()">Save link</button>');
  await tlFillTags(selected);
  tlKindPick(TL_KIND);
}

async function tlNewTag() {
  const input = document.getElementById('tlNewTag');
  const name = (((input || {}).value) || '').trim();
  if (!name) { toast('Type the tag name first', 'error'); return; }
  try {
    const t = await API.post('/tags', { name: name });
    if (input) input.value = '';
    const box = document.getElementById('tlTags');
    if (box && t && t.id) {
      const holder = document.createElement('div');
      holder.innerHTML = tlTagCheckboxes([t], [String(t.id)]);
      box.appendChild(holder.firstChild);
      toast('Tag created and ticked', 'success');
    }
  } catch (e) {
    toast('Could not create the tag: ' + e.message, 'error');
  }
}

async function tlSaveLink() {
  const url = ((((document.getElementById('tlUrl') || {}).value) || '')).trim();
  const label = ((((document.getElementById('tlLabel') || {}).value) || '')).trim();
  if (!url) { toast('Destination URL is required', 'error'); return; }
  const tagIds = Array.prototype.slice
    .call(document.querySelectorAll('.tlTagCb'))
    .filter(function (cb) { return cb.checked; })
    .map(function (cb) { return cb.value; });
  const body = { target_url: url, label: label, link_kind: TL_KIND, tag_ids: tagIds };
  try {
    if (TL_EDITING) {
      await API.put('/tracked-links/' + TL_EDITING, body);
      closeModal();
      toast('Link saved', 'success');
      loadTrackedLinksTab();
    } else {
      const r = await API.post('/tracked-links', body);
      tlShowCreatedLink(tlAbsUrl((r && (r.tracking_url || r.slug)) || ''), url);
      loadTrackedLinksTab();
    }
  } catch (e) {
    toast('Could not save the link: ' + e.message, 'error');
  }
}

function tlDeleteLink(id) {
  if (!window.confirm('Delete this tracked link? Its tracking URL will stop redirecting and its click count is removed.')) return;
  API.del('/tracked-links/' + id).then(function () {
    toast('Tracked link deleted', 'success');
    loadTrackedLinksTab();
  }).catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['tracked-links'] = () => {
    return pageHeader('Tracked Links', 'Track clicks, and tag the people who make them',
      '<button class="btn btn-primary btn-sm" onclick="showAddLinkModal()">+ New Tracked Link</button>') +
    '<div id="trackedLinksTable"><div class="loading-wrap"><div class="spinner"></div> Loading tracked links...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['tracked-links'] = async () => { await loadTrackedLinksTab(); };
