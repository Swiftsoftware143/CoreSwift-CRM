/* CoreSwift console module: tracked-links
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); this file owns the
 * Tracked Links screen: the list, the per-link editor, and the click numbers.
 *
 * KANBAN t_8c8bdba2 (David, 2026-12-08): a link can apply a tag when it is clicked. Every link
 * in an email, broadcast, signature and automation message is rewritten per recipient into a
 * signed redirect, so a click is both attribution and a behavioural trigger.
 *
 * KANBAN t_30de16b1 (David, 2026-12-26 link-tagging spec): the editor now picks a LINK TYPE from
 * the catalogue (Survey, Offer, Booking, Content, Download, Outgoing, Preference choice, Custom),
 * which auto-fills its default click tag; an optional automation to start; an optional completion
 * tag that lands only on a completion signal (or after N survey clicks); and bot filtering.
 *
 * KANBAN t_8a0575be (2026-12-28): the catalogue is now PER TENANT (rename a type, change its
 * default tag, switch it off, or add your own — one workspace never changes another's). The tag
 * field is a type-ahead: type to filter the account's tags, tick several, or create one on the
 * spot when nothing matches; a preference link takes a Topic instead and tags interest-<topic>.
 *
 *   SOURCE OF TRUTH: GET /api/tracked-links answers
 *     {"links":[{id, slug, target_url, label, link_kind, category, automation_rule_id,
 *                automation_rule_name, completion_tag_id, completion_tag_name,
 *                completion_after_clicks, bot_filter, created_at, click_count, bot_click_count,
 *                people_count, completed_count, last_clicked_at, tags:[{id,name,color}]}]}
 *   GET  /api/tracked-links/catalog          -> {"categories":[{slug,label,click_tag_name,...}]}
 *   POST /api/tracked-links/catalog  {label, click_tag_name?, slug?} -> add a custom type
 *   PATCH /api/tracked-links/catalog/:slug  {is_enabled?, label?, click_tag_name?,
 *                                             completion_tag_name?, completion_after_clicks?}
 *   GET  /api/tracked-links/:id/clicks       -> {"link_id":..,"contacts":[...],"bot_clicks":N}
 *   POST /api/tracked-links  {target_url, label?, category?, tag_ids?[], tag_names?[], topic?,
 *                             automation_rule_id?, completion_tag_id?, completion_after_clicks?,
 *                             bot_filter?}
 *   PUT  /api/tracked-links/:id  (same fields; "" or "none" clears automation/completion)
 *   DELETE /api/tracked-links/:id
 */
var TL_EDITING = null;
var TL_CATEGORY = 'custom';
var TL_CATALOG = [];
var TL_RULES = [];
var TL_TAGS = [];
var TL_SELECTED_TAGS = [];

function tlAbsUrl(v) {
  const s = String(v == null ? '' : v).trim();
  if (!s) return '';
  if (/^https?:\/\//i.test(s)) return s;
  const origin = (window.location && window.location.origin) || '';
  return origin + (s.charAt(0) === '/' ? s : '/track/' + encodeURIComponent(s));
}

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

function tlCategoryLabel(slug) {
  const c = TL_CATALOG.filter(function (x) { return x.slug === slug; })[0];
  if (c) return c.label;
  const map = { interest: 'Offer', visited: 'Content', offer: 'Offer', custom: 'Custom' };
  return map[String(slug || 'custom')] || 'Custom';
}

function tlCategoryOptions(selected) {
  const opts = TL_CATALOG.length
    ? TL_CATALOG
    : [{ slug: 'custom', label: 'Custom' }];
  return opts.map(function (c) {
    return '<option value="' + escapeHtmlAttr(c.slug) + '"' + (c.slug === selected ? ' selected' : '') + '>' +
      escapeHtml(c.label) + (c.click_tag_name ? ' — ' + escapeHtml(c.click_tag_name) : '') + '</option>';
  }).join('');
}

function tlAutomationOptions(selected) {
  const rules = Array.isArray(TL_RULES) ? TL_RULES : [];
  let html = '<option value="">None</option>';
  rules.forEach(function (r) {
    html += '<option value="' + escapeHtmlAttr(String(r.id)) + '"' +
      (String(r.id) === String(selected || '') ? ' selected' : '') + '>' +
      escapeHtml(String(r.name || r.trigger_type || 'Automation')) + '</option>';
  });
  return html;
}

function tlTagSelectOptions(selected) {
  let html = '<option value="">None (completion signal not tracked)</option>';
  TL_TAGS.forEach(function (t) {
    html += '<option value="' + escapeHtmlAttr(String(t.id)) + '"' +
      (String(t.id) === String(selected || '') ? ' selected' : '') + '>' +
      escapeHtml(String(t.name)) + '</option>';
  });
  return html;
}

// §4: the same dedupe key the server uses (src/security/tag_name.rs::key) so the type-ahead
// offers an existing tag instead of ever proposing a second near-duplicate spelling.
function tlKeyOf(s) {
  return String(s == null ? '' : s)
    .toLowerCase().trim()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

// A preference link's topic becomes interest-<topic> client-side (the server dedupes/normalises
// it like any other tag_names entry), so the owner never types the prefix themselves.
function tlTopicTagName(topic) {
  const t = tlKeyOf(topic);
  return t ? ('interest-' + t) : '';
}

async function tlLoadCatalogAndRules() {
  try {
    const cat = await API.get('/tracked-links/catalog');
    TL_CATALOG = (cat && Array.isArray(cat.categories)) ? cat.categories : [];
  } catch (e) { TL_CATALOG = []; }
  try {
    const r = await API.get('/automation/rules');
    TL_RULES = famList(r, 'rules');
  } catch (e) { TL_RULES = []; }
}

async function loadTrackedLinksTab() {
  const el = document.getElementById('trackedLinksTable');
  if (!el) return;
  try {
    await tlLoadCatalogAndRules();
    const links = famList(await API.get('/tracked-links'), 'links');
    const rows = links.map(function (l) {
      const slug = String(l.slug || '');
      const abs = tlAbsUrl(slug);
      const clicks = (typeof l.click_count === 'number' && isFinite(l.click_count)) ? String(l.click_count) : '0';
      const bots = (typeof l.bot_click_count === 'number' && l.bot_click_count > 0)
        ? '<div style="font-size:11px;color:var(--text-muted)">' + l.bot_click_count + ' filtered</div>' : '';
      const last = l.last_clicked_at ? new Date(l.last_clicked_at).toLocaleString() : '—';
      const auto = l.automation_rule_id
        ? '<span style="font-size:12px">' + escapeHtml(String(l.automation_rule_name || 'Automation')) + '</span>'
        : '<span style="color:var(--text-muted)">—</span>';
      return [
        '<div style="font-weight:600">' + escapeHtml(String(l.label || l.target_url || 'Link')) + '</div>' +
          '<div style="font-size:11px;color:var(--text-muted)">' + escapeHtml(tlCategoryLabel(l.category || l.link_kind)) + '</div>',
        (l.target_url
          ? '<a href="' + escapeHtmlAttr(String(l.target_url)) + '" target="_blank" rel="noopener">' + escapeHtml(String(l.target_url)) + '</a>'
          : '—') +
          (abs
            ? '<div style="font-size:11px;color:var(--text-muted)">share URL ' +
              '<button class="btn btn-ghost btn-xs" data-url="' + escapeHtmlAttr(abs) + '"' +
              ' onclick="tlCopyUrl(this.getAttribute(\'data-url\'), this)" title="Copy the hand-share URL">copy</button></div>'
            : ''),
        tlTagBadges(l),
        auto,
        '<button class="btn btn-ghost btn-sm" title="See who clicked" onclick="tlShowClicks(\'' +
          escapeHtmlAttr(String(l.id)) + '\', \'' + escapeHtmlAttr(String(l.label || l.target_url || 'Link')) + '\')">' +
          clicks + '</button>' + bots,
        last,
        '<button class="btn btn-ghost btn-xs" onclick="tlEditLink(\'' + escapeHtmlAttr(String(l.id)) + '\')">Edit</button>' +
          '<button class="btn btn-ghost btn-xs" onclick="tlDeleteLink(\'' + escapeHtmlAttr(String(l.id)) + '\')">Delete</button>'
      ];
    });
    el.innerHTML = card('Tracked Links (' + links.length + ')',
      dataTable(['Link', 'Destination', 'On click applies', 'Automation', 'Clicks', 'Last click', 'Actions'], rows,
        'No tracked links yet. Links inside your emails are tracked automatically; add one here to choose a link type, tag and automation.'), '');
  } catch (e) {
    el.innerHTML = card('Tracked Links', (e && e.planGate)
      ? '<div class="empty-state"><div class="empty-icon">🔒</div>' +
        '<h3>Tracked Links is not included in this plan</h3>' +
        '<p>' + escapeHtml(e.planMessage || 'Tracked Links is not available on your current plan. Upgrade to access it.') +
        ' This module may be switched off on your plan — check <strong>Features &amp; Plans</strong>.</p>' +
        '<button class="btn btn-secondary" onclick="openUpgradeModal()">View Plans</button></div>'
      : '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed('your tracked links')) + '</p>');
  }
}

// Who clicked: the click number opens this people list.
async function tlShowClicks(id, label) {
  let data;
  try { data = await API.get('/tracked-links/' + encodeURIComponent(id) + '/clicks'); }
  catch (e) { toast('Could not load the people who clicked: ' + e.message, 'error'); return; }
  const people = (data && Array.isArray(data.contacts)) ? data.contacts : [];
  const rows = people.map(function (p) {
    return [
      escapeHtml(String(p.name || '—')),
      escapeHtml(String(p.email || '—')),
      String(p.clicks || 0),
      p.completed ? '<span class="badge" style="background:#059669;color:#fff">Completed</span>' : '<span style="color:var(--text-muted)">Clicked</span>',
      p.last_clicked_at ? new Date(p.last_clicked_at).toLocaleString() : '—'
    ];
  });
  const botNote = (data && data.bot_clicks)
    ? '<div style="margin-top:8px;font-size:12px;color:var(--text-muted)">' + data.bot_clicks +
      ' bot/scanner click(s) were filtered out and did not tag anybody.</div>'
    : '';
  showModal('People who clicked — ' + escapeHtml(String(label || 'link')),
    (people.length
      ? dataTable(['Contact', 'Email', 'Clicks', 'Status', 'Last click'], rows, '')
      : '<div class="empty-state"><div class="empty-icon">👤</div><h3>No real clicks yet</h3><p>When somebody clicks this link they are listed here and their tags and automations run.</p></div>') +
    botNote,
    '<button class="btn btn-primary" onclick="closeModal()">Close</button>', true);
}

function tlSetCategory(slug) {
  TL_CATEGORY = slug;
  const sel = document.getElementById('tlCategory');
  if (sel && sel.value !== slug) sel.value = slug;
  const cat = TL_CATALOG.filter(function (c) { return c.slug === slug; })[0] || {};
  const hint = document.getElementById('tlCompletionHint');
  if (hint) {
    hint.textContent = cat.completion_tag_name
      ? 'Completed tag (' + cat.completion_tag_name + ') applies only on the completion signal' +
        (cat.completion_after_clicks >= 2 ? ', or after ' + cat.completion_after_clicks + ' real clicks.' : '.')
      : 'Default click tag is pre-ticked below. Untick it to count clicks only.';
  }
  const topicRow = document.getElementById('tlTopicRow');
  if (topicRow) topicRow.style.display = (slug === 'preference') ? '' : 'none';
  // The type's default click tag pre-ticks itself — created on this workspace when missing —
  // except preference/custom, which name none (a preference link tags interest-<topic> instead).
  if (cat.click_tag_name && slug !== 'preference' && slug !== 'custom') {
    const key = tlKeyOf(cat.click_tag_name);
    const existing = TL_TAGS.filter(function (t) { return tlKeyOf(t.name) === key; })[0];
    if (existing) {
      if (TL_SELECTED_TAGS.indexOf(String(existing.id)) < 0) TL_SELECTED_TAGS.push(String(existing.id));
      tlRenderTagChips();
    } else {
      API.post('/tags', { name: cat.click_tag_name }).then(function (t) {
        if (!t || !t.id) return;
        TL_TAGS.push(t);
        if (TL_SELECTED_TAGS.indexOf(String(t.id)) < 0) TL_SELECTED_TAGS.push(String(t.id));
        tlRenderTagChips();
      }).catch(function () {});
    }
  }
}

// ── The tag field (kanban t_8a0575be): type to filter, tick several, or create one on the spot
// when nothing matches. tlKeyOf is the same dedupe key the server applies, so the "Create" row
// never appears over a tag that already exists under a different spelling.
function tlTagChip(t) {
  return '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff;display:inline-flex;align-items:center;gap:5px">' +
    escapeHtml(String(t.name)) +
    '<button type="button" onclick="tlTagToggle(\'' + escapeHtmlAttr(String(t.id)) + '\')" ' +
      'style="background:none;border:none;color:#fff;cursor:pointer;font-size:13px;line-height:1;padding:0" ' +
      'title="Untick this tag">×</button></span>';
}

function tlRenderTagChips() {
  const box = document.getElementById('tlTagChips');
  if (!box) return;
  const chosen = TL_TAGS.filter(function (t) { return TL_SELECTED_TAGS.indexOf(String(t.id)) >= 0; });
  box.innerHTML = chosen.length ? chosen.map(tlTagChip).join(' ')
    : '<span style="color:var(--text-muted);font-size:13px">No tags ticked — the click is counted but tags nobody.</span>';
}

function tlTagToggle(id) {
  const sid = String(id);
  const i = TL_SELECTED_TAGS.indexOf(sid);
  if (i >= 0) TL_SELECTED_TAGS.splice(i, 1); else TL_SELECTED_TAGS.push(sid);
  tlRenderTagChips();
  tlTagSearchInput();
}

function tlTagSearchInput() {
  const input = document.getElementById('tlTagSearch');
  const results = document.getElementById('tlTagResults');
  if (!input || !results) return;
  const q = input.value.trim();
  const qKey = tlKeyOf(q);
  const matches = q
    ? TL_TAGS.filter(function (t) { return String(t.name).toLowerCase().indexOf(q.toLowerCase()) >= 0; })
    : TL_TAGS.slice();
  const exact = q ? TL_TAGS.filter(function (t) { return tlKeyOf(t.name) === qKey; })[0] : null;
  let html = matches.slice(0, 30).map(function (t) {
    const on = TL_SELECTED_TAGS.indexOf(String(t.id)) >= 0;
    return '<div style="display:flex;align-items:center;gap:8px;padding:5px 8px;cursor:pointer" ' +
      'onclick="tlTagToggle(\'' + escapeHtmlAttr(String(t.id)) + '\')">' +
      '<input type="checkbox" tabindex="-1" style="pointer-events:none"' + (on ? ' checked' : '') + '>' +
      '<span class="badge" style="background:' + (t.color || 'var(--accent-subtle)') + ';color:#fff">' + escapeHtml(String(t.name)) + '</span>' +
      '</div>';
  }).join('');
  if (q && !exact) {
    html += '<div style="padding:5px 8px;cursor:pointer;color:var(--accent)" onclick="tlTagCreateFromSearch()">' +
      '＋ Create “' + escapeHtml(q) + '”</div>';
  }
  if (!html) html = '<div style="padding:5px 8px;color:var(--text-muted);font-size:13px">No tags yet — type a name to create one.</div>';
  results.innerHTML = html;
  results.style.display = 'block';
}

function tlTagResultsHide() {
  setTimeout(function () {
    const r = document.getElementById('tlTagResults');
    if (r) r.style.display = 'none';
  }, 150);
}

async function tlTagCreateFromSearch() {
  const input = document.getElementById('tlTagSearch');
  const name = ((input || {}).value || '').trim();
  if (!name) return;
  try {
    const t = await API.post('/tags', { name: name });
    if (!t || !t.id) return;
    TL_TAGS.push(t);
    TL_SELECTED_TAGS.push(String(t.id));
    if (input) input.value = '';
    tlRenderTagChips();
    tlTagSearchInput();
    tlShowAutomationShortcut(t);
    toast('Tag created and ticked', 'success');
  } catch (e) {
    toast('Could not create the tag: ' + e.message, 'error');
  }
}

// A brand-new tag starts with no automation. This one-line shortcut opens the New Rule modal
// already set to "Tag added" / this tag, so starting one is a single extra click.
function tlShowAutomationShortcut(tag) {
  const box = document.getElementById('tlTagAutoShortcut');
  if (!box || !tag || !tag.id) return;
  box.innerHTML = '<button type="button" class="btn btn-ghost btn-xs" onclick="openNewRuleWithPreset({trigger_type:\'TagAdded\',trigger_config:{tag_id:\'' +
    escapeHtmlAttr(String(tag.id)) + '\'}})">Use “' + escapeHtml(String(tag.name)) + '” to start an automation</button>';
}

async function tlFillTags(selected) {
  TL_SELECTED_TAGS = (selected || []).map(String);
  const input = document.getElementById('tlTagSearch');
  if (input) input.value = '';
  const shortcut = document.getElementById('tlTagAutoShortcut');
  if (shortcut) shortcut.innerHTML = '';
  try {
    TL_TAGS = famList(await API.get('/tags'), 'tags').filter(function (t) { return t.is_active !== false; });
  } catch (e) {
    TL_TAGS = [];
  }
  tlRenderTagChips();
  tlTagSearchInput();
}

function tlLinkForm(l) {
  const editing = !!l;
  const category = editing ? String(l.category || 'custom') : 'custom';
  const completionTag = editing ? String(l.completion_tag_id || '') : '';
  const completionAfter = editing ? Number(l.completion_after_clicks || 0) : 0;
  const botFilter = (!editing || l.bot_filter !== false);
  const autoRule = editing ? String(l.automation_rule_id || '') : '';
  return (
    '<div class="form-group"><label for="tlCategory">Link type</label>' +
      '<select id="tlCategory" onchange="tlSetCategory(this.value)">' + tlCategoryOptions(category) + '</select>' +
      '<span class="form-hint" id="tlCompletionHint">Pick the type the recipient is being asked for.</span></div>' +
    '<div class="form-group"><label for="tlLabel">Label</label>' +
      '<input type="text" id="tlLabel" maxlength="120" placeholder="Label shown in the click log" value="' +
        escapeHtmlAttr(editing ? String(l.label || '') : '') + '"></div>' +
    '<div class="form-group"><label for="tlUrl">Destination URL</label>' +
      '<input type="url" id="tlUrl" placeholder="https://example.com/offer" value="' +
        escapeHtmlAttr(editing ? String(l.target_url || '') : '') + '"></div>' +
    '<div class="form-group" id="tlTopicRow" style="display:none"><label for="tlTopic">Topic</label>' +
      '<input type="text" id="tlTopic" maxlength="80" placeholder="e.g. product updates">' +
      '<span class="form-hint">Tags the contact <code>interest-&lt;topic&gt;</code> on a real click — no need to type the prefix.</span></div>' +
    '<div class="form-group"><label>On click, apply tag(s)</label>' +
      '<div id="tlTagChips" style="margin-bottom:6px"></div>' +
      '<div style="position:relative">' +
        '<input type="text" id="tlTagSearch" placeholder="Type to find or create a tag" autocomplete="off" ' +
          'oninput="tlTagSearchInput()" onfocus="tlTagSearchInput()" onblur="tlTagResultsHide()">' +
        '<div id="tlTagResults" style="display:none;position:absolute;left:0;right:0;z-index:20;' +
          'background:var(--bg-card,#fff);border:1px solid var(--border);border-radius:6px;' +
          'margin-top:2px;max-height:170px;overflow:auto;box-shadow:0 4px 10px rgba(0,0,0,.12)"></div>' +
      '</div>' +
      '<div id="tlTagAutoShortcut" style="margin-top:6px"></div>' +
      '<span class="form-hint">Tick several tags, or type a name nothing matches and create it on the spot. The default tag for the type is ticked for you.</span></div>' +
    '<div class="form-group"><label for="tlAutomation">When clicked, start automation</label>' +
      '<select id="tlAutomation">' + tlAutomationOptions(autoRule) + '</select>' +
      '<span class="form-hint">Optional. The automation is entered once per contact (re-entry only if the rule allows it).</span></div>' +
    '<div class="form-group"><label for="tlCompletionTag">Completion tag (clicked vs completed)</label>' +
      '<select id="tlCompletionTag">' + tlTagSelectOptions(completionTag) + '</select>' +
      '<span class="form-hint">Applied ONLY on the completion signal (or after the click threshold), never on a plain click.</span></div>' +
    '<div class="form-group"><label for="tlCompletionAfter">Complete after N real clicks (0 = completion signal only)</label>' +
      '<input type="number" id="tlCompletionAfter" min="0" max="100" value="' + String(completionAfter) + '"></div>' +
    '<div class="form-group"><label style="display:flex;align-items:center;gap:8px;font-weight:400">' +
      '<input type="checkbox" id="tlBotFilter"' + (botFilter ? ' checked' : '') + '> ' +
      'Ignore bot and scanner clicks (no tag, no automation for them)</label></div>'
  );
}

async function showAddLinkModal() {
  TL_EDITING = null;
  TL_CATEGORY = 'custom';
  await tlLoadCatalogAndRules();
  showModal('Tracked Link', tlLinkForm(null),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tlSaveLink()">Save link</button>');
  await tlFillTags([]);
  tlSetCategory(TL_CATEGORY);
}

async function tlEditLink(id) {
  TL_EDITING = id;
  let l = null;
  try {
    const links = famList(await API.get('/tracked-links'), 'links');
    l = links.filter(function (x) { return String(x.id) === String(id); })[0] || null;
  } catch (e) { toast('Could not load that link: ' + e.message, 'error'); return; }
  if (!l) { toast('That link is no longer on this account', 'error'); return; }
  TL_CATEGORY = String(l.category || 'custom');
  await tlLoadCatalogAndRules();
  const selected = (Array.isArray(l.tags) ? l.tags : []).map(function (t) { return String(t.id); });
  showModal('Edit Tracked Link', tlLinkForm(l),
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tlSaveLink()">Save link</button>');
  await tlFillTags(selected);
  tlSetCategory(TL_CATEGORY);
}

async function tlSaveLink() {
  const url = ((((document.getElementById('tlUrl') || {}).value) || '')).trim();
  const label = ((((document.getElementById('tlLabel') || {}).value) || '')).trim();
  if (!url) { toast('Destination URL is required', 'error'); return; }
  const catSel = document.getElementById('tlCategory');
  if (catSel && catSel.value) TL_CATEGORY = catSel.value;
  const tagIds = TL_SELECTED_TAGS.slice();
  const tagNames = [];
  if (TL_CATEGORY === 'preference') {
    const topic = ((((document.getElementById('tlTopic') || {}).value) || '')).trim();
    const name = tlTopicTagName(topic);
    if (name) tagNames.push(name);
  }
  const automation = ((((document.getElementById('tlAutomation') || {}).value) || '')).trim();
  const completion = ((((document.getElementById('tlCompletionTag') || {}).value) || '')).trim();
  const completionAfter = parseInt((((document.getElementById('tlCompletionAfter') || {}).value) || '0'), 10) || 0;
  const botFilter = !!((document.getElementById('tlBotFilter') || {}).checked);
  const body = {
    target_url: url,
    label: label,
    category: TL_CATEGORY,
    tag_ids: tagIds,
    tag_names: tagNames,
    automation_rule_id: automation || 'none',
    completion_tag_id: completion || 'none',
    completion_after_clicks: completionAfter,
    bot_filter: botFilter
  };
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
  if (!confirmThen('Delete this tracked link? Its tracking URL will stop redirecting and its click count is removed.')) return;
  API.del('/tracked-links/' + id).then(function () {
    toast('Tracked link deleted', 'success');
    loadTrackedLinksTab();
  }).catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}


// Link types (kanban t_8a0575be): THIS workspace's own copy of the catalogue. Every row is
// editable — rename it, change its default click or completion tag, set the completion
// threshold, or switch it off — and one workspace's edits never touch another's. The launch
// eight are always in the picker; the rest switch on here and then appear in the link-type
// dropdown with their own default click tag.
async function tlRenderTypes() {
  const el = document.getElementById('trackedLinksTypes');
  if (!el) return;
  let cats = [];
  try {
    const d = await API.get('/tracked-links/catalog?include_disabled=true');
    cats = (d && Array.isArray(d.categories)) ? d.categories : [];
  } catch (e) { el.innerHTML = ''; return; }
  if (!cats.length) { el.innerHTML = ''; return; }
  const on = cats.filter(function (c) { return c.is_enabled; });
  const rows = cats.map(function (c) {
    const slug = escapeHtmlAttr(String(c.slug));
    const badge = c.is_system
      ? '<div style="margin-top:4px"><span class="badge badge-muted">System default — editable</span></div>'
      : '<div style="margin-top:4px"><span class="badge badge-info">Your own type</span></div>';
    return [
      '<input type="text" id="tlCatLabel-' + slug + '" value="' + escapeHtmlAttr(String(c.label)) + '" style="width:100%">' + badge,
      '<input type="text" id="tlCatClick-' + slug + '" value="' + escapeHtmlAttr(String(c.click_tag_name || '')) + '" placeholder="none" style="width:100%">',
      '<input type="text" id="tlCatComplete-' + slug + '" value="' + escapeHtmlAttr(String(c.completion_tag_name || '')) + '" placeholder="none" style="width:100%">',
      '<input type="number" id="tlCatAfter-' + slug + '" min="0" max="100" value="' + String(c.completion_after_clicks || 0) + '" style="width:72px">',
      c.is_enabled
        ? '<span class="badge badge-success">In the picker</span>'
        : '<span class="badge badge-muted">Hidden</span>',
      '<button class="btn btn-secondary btn-xs" onclick="tlSaveCategory(\'' + slug + '\')">Save</button> ' +
      '<button class="btn btn-ghost btn-xs" data-ops="link-type-toggle" onclick="tlToggleType(\'' + slug + '\',' +
        (c.is_enabled ? 'false' : 'true') + ')">' + (c.is_enabled ? 'Hide' : 'Switch on') + '</button>'
    ];
  });
  el.innerHTML = card('Link types (' + on.length + ' in the picker of ' + cats.length + ')',
    '<p style="color:var(--text-secondary);margin:0 0 10px">Every type here is this workspace’s own copy — rename it, ' +
    'change its default click or completion tag, set the completion threshold, or switch it off, and no other workspace is ' +
    'affected. The link-type dropdown starts with Survey, Offer, Booking, Content, Download, Outgoing, Preference choice and ' +
    'Custom. Switch on any other type and it joins the dropdown with its own default tag — for example Quiz tags people ' +
    '“Clicked Quiz”. Switching a type off hides it from the dropdown; links already using it keep working.</p>' +
    dataTable(['Label', 'Click tag', 'Completion tag', 'After N clicks', 'Picker', 'Actions'], rows, 'No link types.') +
    '<div style="margin-top:14px;padding-top:12px;border-top:1px solid var(--border)">' +
      '<label style="font-weight:600;display:block;margin-bottom:6px">Add your own link type</label>' +
      '<div style="display:flex;gap:6px;flex-wrap:wrap">' +
        '<input type="text" id="tlNewCatLabel" placeholder="Label, e.g. Partner event" style="flex:1;min-width:160px">' +
        '<input type="text" id="tlNewCatTag" placeholder="Default click tag (optional)" style="flex:1;min-width:160px">' +
        '<button class="btn btn-secondary btn-sm" type="button" onclick="tlAddCategory()">Add link type</button>' +
      '</div></div>', '');
}

async function tlSaveCategory(slug) {
  const val = function (id) { return (((document.getElementById(id) || {}).value) || '').trim(); };
  const label = val('tlCatLabel-' + slug);
  const clickTag = val('tlCatClick-' + slug);
  const completeTag = val('tlCatComplete-' + slug);
  const after = parseInt(val('tlCatAfter-' + slug) || '0', 10) || 0;
  try {
    await API.patch('/tracked-links/catalog/' + encodeURIComponent(slug), {
      label: label,
      click_tag_name: clickTag,
      completion_tag_name: completeTag,
      completion_after_clicks: after
    });
    toast('Link type saved', 'success');
    await tlLoadCatalogAndRules();
    await tlRenderTypes();
  } catch (e) {
    toast('Could not save that link type: ' + e.message, 'error');
  }
}

async function tlAddCategory() {
  const labelEl = document.getElementById('tlNewCatLabel');
  const tagEl = document.getElementById('tlNewCatTag');
  const label = ((labelEl || {}).value || '').trim();
  const tag = ((tagEl || {}).value || '').trim();
  if (!label) { toast('Name the new link type first', 'error'); return; }
  try {
    await API.post('/tracked-links/catalog', { label: label, click_tag_name: tag });
    if (labelEl) labelEl.value = '';
    if (tagEl) tagEl.value = '';
    toast('Link type added', 'success');
    await tlLoadCatalogAndRules();
    await tlRenderTypes();
  } catch (e) {
    toast('Could not add that link type: ' + e.message, 'error');
  }
}

async function tlToggleType(slug, enable) {
  try {
    await API.patch('/tracked-links/catalog/' + encodeURIComponent(slug), { is_enabled: !!enable });
    toast(enable ? 'Link type switched on' : 'Link type hidden', 'success');
    await tlLoadCatalogAndRules();
    await tlRenderTypes();
  } catch (e) {
    toast('Could not change that link type: ' + e.message, 'error');
  }
}

TAB_RENDERERS['tracked-links'] = () => {
    return pageHeader('Tracked Links', 'Track clicks, tag the people who make them, and start automations',
      '<button class="btn btn-primary btn-sm" onclick="showAddLinkModal()">+ New Tracked Link</button>') +
    '<div id="trackedLinksTable"><div class="loading-wrap"><div class="spinner"></div> Loading tracked links...</div></div>' +
    '<div id="trackedLinksTypes" style="margin-top:16px"></div>';
  };

TAB_LOADERS['tracked-links'] = async () => { await loadTrackedLinksTab(); await tlRenderTypes(); };
