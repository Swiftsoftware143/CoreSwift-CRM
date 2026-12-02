/* CoreSwift console module: tracked-links
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */

// (removed) showAddEventModal was a false-success stub with ZERO callers in this console: the
// tenant Google-Calendar integration (loadCalendarTab -> gcOpenNewCalendar),
// never a /api/events list, so a click on it could not be reached. Deleted after a caller census
// (grep -o showAddEventModal -> 1 occurrence = the definition only).
// The admin console's own '+ New Event' is wired to POST /api/events (createEvent above).
// -- Tracked Links (kanban t_bd9470b6; copy-ready URL added by t_8feaf6e0) -------------------
// SOURCE OF TRUTH: GET /api/tracked-links answers {"links":[{id,tenant_id,tag_id,slug,target_url,
// created_at,click_count,tag_name,tag_color}]} (TrackedLinkWithClicks, src/tracked_links/handlers.rs).
// EVERY cell below is one of those keys - no column is invented - and the count in the card header is
// the length of the array the route returned. The list answer carries NO tracking_url key (only the
// CREATE response does, and that one is host-relative: "/track/<slug>"), so the tracking URL is
// COMPOSED here from the row's own slug and this page's origin - no API change, no new column.
// WHY location.origin is the right host: sites/coreswift.conf proxies `location ^~ /track/` to the app
// on BOTH vhosts that serve this shell (app.coreswiftcrm.com and admin.coreswiftcrm.com, kanban
// t_0d241bc7), so the host that served this page is exactly the host that resolves the link - which is
// also what makes rows created BEFORE this change retrievable. `+ Generate Link` POSTs the same route
// with {tag_id, target_url} (CreateTrackedLinkRequest); a row's Delete calls DELETE /api/tracked-links/:id.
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

// Create success state: the URL stays on screen until the admin dismisses it (the old flow toasted it
// for 5 s and then closed the modal, so a dismissed-by-accident URL could never be retrieved again).
function tlShowCreatedLink(abs, target) {
  if (!abs) {
    closeModal();
    toast('Tracked link created, but the route returned no slug to build a URL from', 'error');
    return;
  }
  showModal('Tracked Link Ready',
    '<div class="form-group"><label>Tracking URL</label>' +
      '<div style="display:flex;gap:8px;align-items:center">' +
        '<input type="text" id="tlCreatedUrl" readonly value="' + escapeHtmlAttr(abs) + '" style="flex:1">' +
        '<button class="btn btn-secondary btn-sm" data-url="' + escapeHtmlAttr(abs) + '"' +
        ' onclick="tlCopyUrl(this.getAttribute(\'data-url\'), this)">Copy</button>' +
      '</div>' +
      '<span class="form-hint">Send this link out. Every click is counted on this row and redirects to the destination below.</span></div>' +
    '<div class="form-group"><label>Destination</label>' +
      '<div style="font-size:13px;color:var(--text-secondary)">' + escapeHtml(String(target == null ? '' : target)) + '</div></div>',
    '<button class="btn btn-primary" onclick="closeModal()">Done</button>');
}

async function loadTrackedLinksTab() {
  const el = document.getElementById('trackedLinksTable');
  if (!el) return;
  try {
    const links = famList(await API.get('/tracked-links'), 'links');
    const rows = links.map(function (l) {
      const slug = String(l.slug || '');
      const tag = l.tag_name
        ? '<span class="badge" style="background:' + (l.tag_color || 'var(--accent-subtle)') + ';color:#fff">' + escapeHtml(l.tag_name) + '</span>'
        : '—';
      const abs = tlAbsUrl(slug);
      return [
        (abs
          ? '<a href="' + escapeHtmlAttr(abs) + '" target="_blank" rel="noopener">' + escapeHtml(abs) + '</a>' +
            ' <button class="btn btn-ghost btn-xs" data-url="' + escapeHtmlAttr(abs) + '"' +
            ' onclick="tlCopyUrl(this.getAttribute(\'data-url\'), this)" title="Copy this tracking URL">Copy</button>' +
            '<div style="font-size:11px;color:var(--text-muted)">slug ' + escapeHtml(slug) + '</div>'
          : '\u2014'),
        tag,
        l.target_url
          ? '<a href="' + escapeHtmlAttr(String(l.target_url)) + '" target="_blank" rel="noopener">' + escapeHtml(String(l.target_url)) + '</a>'
          : '—',
        (typeof l.click_count === 'number' && isFinite(l.click_count)) ? String(l.click_count) : '—',
        l.created_at ? new Date(l.created_at).toLocaleDateString() : '—',
        '<button class="btn btn-ghost btn-xs" onclick="tlDeleteLink(\'' + escapeHtmlAttr(String(l.id)) + '\')">Delete</button>'
      ];
    });
    el.innerHTML = card('Tracked Links (' + links.length + ')',
      dataTable(['Tracking URL', 'Tag', 'Destination', 'Clicks', 'Created', 'Actions'], rows,
        'No tracked links yet. Generate a tracked URL to monitor clicks and conversions.'), '');
  } catch (e) {
    const msg = String((e && e.message) || e);
    // A 402 is the module gate (FeatureGate "tracked_links", src/tracked_links/mod.rs): this
    // workspace's plan does not include the module, so NO SOURCE answered. That is not "you have no
    // links" and it must not be dressed up as an empty list. Test the gate FLAG, not a string — the
    // client's message is now the server's own sentence, which does not contain "Payment required".
    el.innerHTML = card('Tracked Links', (e && e.planGate)
      ? '<div class="empty-state"><div class="empty-icon">🔒</div>' +
        '<h3>Tracked Links is not included in this plan</h3>' +
        '<p>' + escapeHtml(e.planMessage || 'Tracked Links is not available on your current plan. Upgrade to access it.') +
        ' This module may be switched off on your plan — check <strong>Features &amp; Plans</strong>.</p>' +
        '<button class="btn btn-secondary" onclick="openUpgradeModal()">View Plans</button></div>'
      : '<p style="color:var(--text-secondary)">' + escapeHtml(readFailed('your tracked links')) + '</p>');
  }
}

// `+ Generate Link`. The modal was a stub: two inputs with NO ids, and a Generate button whose only job
// was closeModal() + toast('Link generated','success') - POST /api/tracked-links was never called and no
// row was ever created. The route needs {tag_id, target_url} and refuses a tag that is not one of this
// workspace's active tags, so the Tag picker is filled from GET /api/tags (the Tags tab's own source).
async function showAddLinkModal() {
  showModal('Generate Tracked Link',
    '<div class="form-group"><label>Tag</label><select id="tlTag"><option value="">Loading tags...</option></select>' +
      '<span class="form-hint">A tracked link belongs to one of this account\u2019s tags.</span></div>' +
    '<div class="form-group"><label>Destination URL</label>' +
      '<input type="url" id="tlUrl" placeholder="https://example.com/offer"></div>',
    '<button class="btn btn-ghost" onclick="closeModal()">Cancel</button>' +
    '<button class="btn btn-primary" onclick="tlCreateLink()">Generate</button>');
  try {
    const tags = famList(await API.get('/tags'), 'tags');
    const sel = document.getElementById('tlTag');
    if (!sel) return;                    // the modal was closed while the tags were loading
    sel.innerHTML = tags.length
      ? tags.map(function (t) {
          return '<option value="' + escapeHtmlAttr(String(t.id)) + '">' + escapeHtml(t.name) + '</option>';
        }).join('')
      : '<option value="">No tags yet - create one on the Tags tab first</option>';
  } catch (e) {
    const sel = document.getElementById('tlTag');
    if (sel) sel.innerHTML = '<option value="">Could not load tags: ' + escapeHtml(String(e.message)) + '</option>';
  }
}

async function tlCreateLink() {
  const url = ((((document.getElementById('tlUrl') || {}).value) || '')).trim();
  const tag = ((((document.getElementById('tlTag') || {}).value) || '')).trim();
  if (!tag) { toast('Pick a tag - a tracked link must belong to one', 'error'); return; }
  if (!url) { toast('Destination URL is required', 'error'); return; }
  try {
    const r = await API.post('/tracked-links', { tag_id: tag, target_url: url });
    // The success state is a MODAL, not a toast: the URL has to survive the toast's 5 s life so the
    // customer can still copy it after reading the dialog (kanban t_8feaf6e0).
    tlShowCreatedLink(tlAbsUrl((r && (r.tracking_url || r.slug)) || ''), url);
    loadTrackedLinksTab();
  } catch (e) {
    // the route answers the reason: 404 "Tag ... not found or inactive", 402 when the module is off
    toast('Could not create link: ' + e.message, 'error');
  }
}

function tlDeleteLink(id) {
  if (!window.confirm('Delete this tracked link? Its tracking URL will stop redirecting.')) return;
  API.del('/tracked-links/' + id).then(function () {
    toast('Tracked link deleted', 'success');
    loadTrackedLinksTab();
  }).catch(function (e) { toast('Delete failed: ' + e.message, 'error'); });
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['tracked-links'] = () => {
    // The rows come from the loader below (TAB_LOADERS['tracked-links'] -> loadTrackedLinksTab).
    // This renderer used to return a HARD-CODED "No tracked links yet" empty state and issue NO
    // request at all, so an account whose links really exist was told it had none - while the
    // dashboard tile counted the very same route (kanban t_bd9470b6).
    return pageHeader('Tracked Links', 'Generate trackable URLs for campaigns',
      '<button class="btn btn-primary btn-sm" onclick="showAddLinkModal()">+ Generate Link</button>') +
    '<div id="trackedLinksTable"><div class="loading-wrap"><div class="spinner"></div> Loading tracked links...</div></div>';
  };

/* tab registry entry moved out of the base literal */
TAB_LOADERS['tracked-links'] = async () => { await loadTrackedLinksTab(); };
