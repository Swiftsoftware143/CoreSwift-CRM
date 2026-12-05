/* CoreSwift console module: branding
 * Extracted verbatim from the single-file console (kanban t_19b1ae8a); every statement
 * below is byte-identical to the monolith. This file owns the screens, state and API
 * calls of its feature: removing it (and its nav line) removes exactly that feature.
 */





// ========== SITE CONFIG ==========
let SITE_CONFIG = null;

async function loadSiteConfig() {
  try {
    SITE_CONFIG = await API.get('/admin/site');
    renderSiteConfigForm();
  } catch(e) {
    var siteConfigEl = document.getElementById('siteConfigForm');
    if (!siteConfigEl) return;   // a tab switch replaced the pane; the null write threw here
    siteConfigEl.innerHTML =
      '<div class="card" style="text-align:center;padding:40px"><p style="color:var(--error)">Failed to load site config: '+escapeHtml(e.message)+'</p>'+
      '<button class="btn btn-secondary btn-sm" onclick="loadSiteConfig()">Retry</button></div>';
  }
}

function renderSiteConfigForm() {
  const s = SITE_CONFIG || {};
  const input = (key, label, desc, type, placeholder) => {
    const val = s[key] || '';
    return '<div class="config-item"><div class="config-info"><div class="config-label">'+label+'</div><div class="config-desc">'+desc+'</div></div>'+
      (type==='textarea'
        ? '<textarea id="cfg_'+key+'" style="width:400px;min-height:80px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary);font-family:inherit;resize:vertical" placeholder="'+escapeHtml(placeholder||'')+'">'+escapeHtml(val)+'</textarea>'
        : '<input id="cfg_'+key+'" type="'+type+'" value="'+escapeHtmlAttr(val)+'" placeholder="'+escapeHtml(placeholder||'')+'" style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)">')+
      '</div>';
  };
  const toggle = (key, label, desc) =>
    '<div class="config-item"><div class="config-info"><div class="config-label">'+label+'</div><div class="config-desc">'+desc+'</div></div><label class="toggle"><input id="cfg_'+key+'" type="checkbox" aria-label="'+escapeHtmlAttr(label)+'"'+ (s[key] ? ' checked' : '') +'><span class="toggle-slider"></span></label></div>';

  let html = '';

  // SEO Section
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">🌐 SEO &amp; Meta</div><div class="card-body"><div class="config-list">';
  html += toggle('enable_signups', 'Enable Signups', 'Allow new users to register');
  html += toggle('maintenance_mode', 'Maintenance Mode', 'Put the platform in maintenance mode');
  html += input('title', 'Page Title', 'Browser tab title (50-60 chars)', 'text', 'CoreSwift CRM | Smart CRM');
  html += input('description', 'Meta Description', 'Search snippet (150-160 chars)', 'text', 'All-in-one CRM platform...');
  html += input('keywords', 'Meta Keywords', 'Comma-separated keywords', 'text', 'CRM, sales, pipeline...');
  html += input('og_title', 'OG Title', 'Open Graph / social share title', 'text', 'CoreSwift CRM — All-in-One Platform');
  html += input('og_description', 'OG Description', 'Open Graph / social share description', 'text', 'Automated follow-ups...');
  html += input('og_image_url', 'OG Image URL', 'Full URL to social share image (1200x630px)', 'text', 'https://coreswiftcrm.com/og.png');
  html += input('favicon_url', 'Favicon URL', 'Browser tab icon URL', 'text', 'https://coreswiftcrm.com/favicon.ico');
  html += input('canonical_url', 'Canonical URL', 'Preferred URL for search engines', 'text', 'https://coreswiftcrm.com');
  html += '</div></div></div>';

  // Analytics
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📊 Analytics &amp; Tracking</div><div class="card-body"><div class="config-list">';
  html += input('ga_id', 'Google Analytics ID', 'e.g. G-XXXXXXXXXX or UA-XXXXX-X', 'text', 'G-XXXXXXXXXX');
  html += input('gtm_id', 'Google Tag Manager ID', 'e.g. GTM-XXXXXXX', 'text', 'GTM-XXXXXXX');
  html += input('head_scripts', 'Head Scripts', 'Custom scripts in <head> (one per line)', 'textarea', '<scr' + 'ipt>...</scr' + 'ipt>');
  html += input('body_scripts', 'Body Scripts', 'Custom scripts before </body>', 'textarea', '<scr' + 'ipt>...</scr' + 'ipt>');
  html += '</div></div></div>';

  // Homepage
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">🏠 Homepage Content</div><div class="card-body"><div class="config-list">';
  const hp = s.homepage || {};
  html += '<div class="config-item"><div class="config-info"><div class="config-label">Headline</div><div class="config-desc">Main hero headline on the marketing page</div></div>'+
    '<input id="cfg_homepage_headline" type="text" value="'+escapeHtmlAttr(hp.headline||'')+'" placeholder="The CRM That Works While You Sleep" style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>';
  html += '<div class="config-item"><div class="config-info"><div class="config-label">Sub-headline</div><div class="config-desc">Supporting text below the main headline</div></div>'+
    '<input id="cfg_homepage_subheadline" type="text" value="'+escapeHtmlAttr(hp.subheadline||'')+'" placeholder="Automated follow-ups, smart pipelines..." style="width:400px;padding:8px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary)"></div>';
  html += '</div></div></div>';

  // Legal Pages
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📜 Legal Pages</div><div class="card-body"><div class="config-list">';
  html += input('legal_tos', 'Terms of Service', 'Full ToS content (HTML allowed)', 'textarea', '<h2>Terms of Service</h2>...');
  html += input('legal_privacy', 'Privacy Policy', 'Full privacy policy content (HTML allowed)', 'textarea', '<h2>Privacy Policy</h2>...');
  html += input('legal_refunds', 'Refund &amp; Cancellation Policy', 'Full refunds policy content (HTML allowed)', 'textarea', '<h2>Refund Policy</h2>...');
  html += '</div></div></div>';

  // Schema.org
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">📋 Schema.org JSON-LD</div><div class="card-body"><div class="config-list">';
  html += input('schema_json', 'JSON-LD Schema', 'Structured data for search engines (valid JSON)', 'textarea', '{"@context":"https://schema.org"...}');
  html += '</div></div></div>';

  // Rate Limiting + Session
  html += '<div class="card" style="margin-bottom:20px"><div class="card-header">⚙️ Platform Settings</div><div class="card-body"><div class="config-list">';
  html += input('rate_limit', 'Rate Limit', 'Requests per minute per user', 'number', '60');
  html += input('session_timeout', 'Session Timeout (min)', 'Auto-logout after inactivity', 'number', '30');
  html += '</div></div></div>';

  html += '<p style="color:var(--text-secondary);font-size:.82rem;margin-top:14px">Saving stores the settings for this account. The public marketing page and the legal pages are static files served by nginx, and they are re-rendered from these settings by the host-side applier within 5 minutes.</p>';
  html += '<br><button class="btn btn-primary" onclick="saveSiteConfig()">💾 Save Site Configuration</button> ';
  html += '<button class="btn btn-secondary" onclick="loadSiteConfig()">🔄 Reload</button>';

  var siteConfigEl = document.getElementById('siteConfigForm');
  if (!siteConfigEl) return;   // the pane may be gone (kanban t_518c3f39)
  siteConfigEl.innerHTML = html;
}

async function saveSiteConfig() {
  const getVal = (id) => {
    const el = document.getElementById(id);
    if (!el) return '';
    if (el.type === 'checkbox') return el.checked;
    return el.value;
  };

  const payload = {
    title: getVal('cfg_title'),
    description: getVal('cfg_description'),
    keywords: getVal('cfg_keywords'),
    og_title: getVal('cfg_og_title'),
    og_description: getVal('cfg_og_description'),
    og_image_url: getVal('cfg_og_image_url'),
    favicon_url: getVal('cfg_favicon_url'),
    canonical_url: getVal('cfg_canonical_url'),
    ga_id: getVal('cfg_ga_id'),
    gtm_id: getVal('cfg_gtm_id'),
    head_scripts: getVal('cfg_head_scripts'),
    body_scripts: getVal('cfg_body_scripts'),
    homepage: {
      headline: getVal('cfg_homepage_headline'),
      subheadline: getVal('cfg_homepage_subheadline')
    },
    legal_tos: getVal('cfg_legal_tos'),
    legal_privacy: getVal('cfg_legal_privacy'),
    legal_refunds: getVal('cfg_legal_refunds'),
    schema_json: getVal('cfg_schema_json'),
    enable_signups: getVal('cfg_enable_signups'),
    maintenance_mode: getVal('cfg_maintenance_mode'),
    rate_limit: parseInt(getVal('cfg_rate_limit')) || 60,
    session_timeout: parseInt(getVal('cfg_session_timeout')) || 30
  };

  try {
    const res = await API.put('/admin/site', payload);
    // The save is the DB row. The static marketing/legal pages are materialized on the HOST by
    // /opt/swift/bin/cs-site-apply.sh (the app runs in a container with no mount for them), so the
    // honest copy names that hop instead of claiming this request rewrote them.
    const applied = (res && res.static_pages) || null;
    toast(applied
      ? 'Site configuration saved. Marketing + legal pages refresh within ' + (applied.within_minutes || 5) + ' minutes.'
      : 'Site configuration saved.', 'success');
    SITE_CONFIG = { ...SITE_CONFIG, ...payload };
  } catch(e) {
    toast('Save failed: ' + e.message, 'error');
  }
}

// ── Email branding (kanban t_feab8aff, ported from t_c06a32eb) ────────────────────────────────
// Per-TENANT logo + display name on every transactional mail this account sends. The text half
// is the workspace's OWN settings document (key `email_branding` inside `tenants.settings`, read
// and written by /api/account/:id/settings); the logo BYTES live in `tenant_logos` and are served
// by the PUBLIC GET /api/branding/logo/:id — a mail client fetches that <img> with no credential.
// An account with neither a name nor a logo gets byte-identical mail to before this feature.
const BRANDING_MAX_BYTES = 2031616;

TAB_RENDERERS['branding'] = () => {
  return pageHeader('Branding', 'Set it once — this record is what the client portal sign-in page, the portal, the booking page, the support portal and every email read') +
  card('Brand identity', '' +
    '<div class="form-group"><label for="brandName">Business display name</label>' +
      '<input type="text" id="brandName" maxlength="60" placeholder="e.g. Giraudy Capital" oninput="markBrandingUnsaved();paintBrandPreview()">' +
      '<span class="form-hint">Up to 60 characters. The name your customers see, and the alt text on your logo so a blocked image still says whose page this is.</span></div>' +
    '<div class="form-group"><label for="brandSupportName">Support / portal name</label>' +
      '<input type="text" id="brandSupportName" maxlength="80" placeholder="e.g. Giraudy Capital Support" oninput="markBrandingUnsaved();paintBrandPreview()">' +
      '<span class="form-hint">What your desk and portal call themselves. Leave it blank to use the business display name.</span></div>' +
    '<div class="form-group"><label for="brandEmailFrom">Email &ldquo;from&rdquo; name</label>' +
      '<input type="text" id="brandEmailFrom" maxlength="80" placeholder="e.g. Giraudy Capital" oninput="markBrandingUnsaved()">' +
      '<span class="form-hint">The friendly name on the messages your customers receive. The sending address stays the one this app has verified, so mail keeps arriving.</span></div>' +
    '<div class="form-group"><label for="brandColor">Brand colour &mdash; the ONE colour</label> ' +
      '<input type="color" id="brandColor" value="#6366f1" style="width:64px;height:34px;padding:2px;vertical-align:middle" oninput="syncBrandColourFromPicker();markBrandingUnsaved();paintBrandPreview()"> ' +
      '<input type="text" id="brandColorHex" maxlength="7" placeholder="#6366f1" style="width:96px;font-family:ui-monospace,monospace" oninput="syncBrandColourFromHex();markBrandingUnsaved();paintBrandPreview()">' +
      '<span class="form-hint">Six-digit hex such as #de0a07. Everything else &mdash; the button label, the highlight, the soft tints, the page ground &mdash; is generated from this one value and contrast-checked, so a colour that cannot carry readable text is refused in words instead of painting a broken page.</span></div>' +
    '<div class="form-group"><label for="brandScheme">Scheme model</label>' +
      '<select id="brandScheme" onchange="markBrandingUnsaved();paintBrandPreview()">' +
        '<option value="monochromatic">Monochromatic &mdash; one hue, stepped lightness</option>' +
        '<option value="analogous">Analogous &mdash; a neighbouring hue for highlights</option>' +
      '</select>' +
      '<span class="form-hint">Generated from your colour, so nobody hand-picks six swatches. Monochromatic keeps one hue; analogous takes the neighbouring hue for highlights.</span></div>' +
    '<div class="form-group"><label for="brandPattern">Background texture</label>' +
      '<select id="brandPattern" onchange="markBrandingUnsaved();paintBrandPreview()">' +
        '<option value="none">None</option>' +
        '<option value="dots">Dots</option>' +
        '<option value="grid">Grid</option>' +
        '<option value="diagonal">Diagonal lines</option>' +
      '</select>' +
      '<span class="form-hint">A subtle, low-contrast texture behind the page. Scheme + gradient + texture is the maximum &mdash; there is nothing else to stack.</span></div>' +
    '<div class="form-group"><label style="display:flex;align-items:center;gap:8px;font-weight:600"><input type="checkbox" id="brandGradient" style="width:auto" onchange="markBrandingUnsaved();paintBrandPreview()"> Gradient header and section backgrounds</label>' +
      '<span class="form-hint">A light blend of the same scheme with a sane default stop. Text stays in your readable ink colour over it.</span></div>' +
    '<div id="brandStyleSwatches" class="form-hint" style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px;align-items:center"></div>' +
    '<div id="brandStyleError" class="form-hint" style="margin-top:6px"></div>',
    '<button class="btn btn-primary" data-ops="branding-save" onclick="saveBranding()">Save branding</button>') +
  '<br>' +
  card('Logo', '' +
    '<div class="form-group"><label for="brandLogoFile">Logo image</label>' +
      '<input type="file" id="brandLogoFile" accept="image/png,image/jpeg,image/gif,image/webp">' +
      '<span class="form-hint">PNG, JPEG, GIF or WebP. A bigger image is shrunk for you, and it stays sharp on a phone and on a desktop. SVG is refused — it can run code.</span></div>' +
    '<div id="brandLogoPreviewWrap" style="margin-top:12px"></div>' +
    '<p class="form-hint" style="margin-top:10px">No logo? Everything falls back to your name in plain text — never a broken image.</p>',
    '<button class="btn btn-secondary" data-ops="branding-upload" onclick="uploadBrandingLogo()">Upload logo</button> ' +
    '<button class="btn btn-ghost" data-ops="branding-remove" onclick="removeBrandingLogo()">Remove logo</button>') +
  '<br>' +
  card('Portal address', '' +
    '<p class="form-hint" style="margin-top:0">The address your clients sign in at. One address per workspace; it is the same one the portal is served on.</p>' +
    '<div class="form-group"><label for="portalDomain">Your domain</label>' +
      '<input type="text" id="portalDomain" maxlength="253" placeholder="yourbusiness.com">' +
      '<span class="form-hint">We serve the portal at <code>portal.yourbusiness.com</code>. A DNS record pointing <code>portal</code> at this service is the only other step.</span></div>' +
    '<div id="portalAddressNote" class="form-hint"></div>',
    '<button class="btn btn-secondary" data-ops="branding-portal-save" onclick="savePortalAddress()">Save portal address</button>') +
  '<br>' +
  // THE SIGNATURE (kanban t_b671a0f7). One row per workspace, EDITED here rather than copied into
  // the branding columns: one store, one screen.
  card('Signature (workspace default)', '' +
    '<p class="form-hint" style="margin-top:0">This sits under your logo on every message. An address can use its own wording instead, in the mail client&rsquo;s Signature button.</p>' +
    '<div class="form-group"><label>Name</label><input type="text" id="sigName" maxlength="120" placeholder="e.g. David Giraudy"></div>' +
    '<div class="form-group"><label>Title</label><input type="text" id="sigTitle" maxlength="120" placeholder="e.g. Managing Partner"></div>' +
    '<div class="form-group"><label>Company</label><input type="text" id="sigCompany" maxlength="120" placeholder="e.g. Giraudy Capital"></div>' +
    '<div class="form-group"><label>Phone</label><input type="text" id="sigPhone" maxlength="120" placeholder="e.g. +1 305 555 0100"></div>' +
    '<div class="form-group"><label>Line</label><input type="text" id="sigLine" maxlength="160" placeholder="one short line under the details"></div>' +
    '<div id="sigPreview" style="margin-top:12px"></div>',
    '<button class="btn btn-primary" data-ops="signature-save" onclick="saveSignature()">Save signature</button>') +
  '<br>' +
  card('What it looks like', '' +
    '<p class="form-hint" style="margin-top:0">Your client portal sign-in page, drawn from the values above. Changes appear here as you type; press <strong>Save branding</strong> to publish them.</p>' +
    '<div id="brandLivePreview" style="border:1px solid var(--border,#e5e7eb);border-radius:10px;overflow:hidden;background:#fff"></div>' +
    '<div class="form-hint" style="margin-top:10px">Where this shows, the moment you save:</div>' +
    '<ul id="brandWhereList" class="form-hint" style="margin:6px 0 0 18px;padding:0"></ul>') +
  '<br>' +
  card('Preview the email', '' +
    '<p class="form-hint" style="margin-top:0">The message a new customer receives, rendered by the mailer itself &mdash; your logo, display name and colour included. It shows your <strong>saved</strong> branding: press <strong>Save branding</strong> to see a change here.</p>' +
    '<div id="brandPreviewSubject" style="font-weight:600;font-size:13.5px;color:var(--text-primary);margin:12px 0 8px"></div>' +
    '<iframe id="brandPreviewFrame" sandbox="" title="Email preview" style="width:100%;height:440px;border:1px solid var(--border,#e5e7eb);border-radius:8px;background:#fff"></iframe>' +
    '<div id="brandPreviewNote" class="form-hint" style="margin-top:8px"></div>',
    '<button class="btn btn-secondary" data-ops="branding-preview-send" onclick="sendBrandPreviewEmail()">Send me a test email</button>') +
  '<div id="brandingStatus" style="margin-top:10px;color:var(--text-muted)"></div>';
};

TAB_LOADERS['branding'] = loadBrandingTab;

async function loadBrandingTab() {
  const status = document.getElementById('brandingStatus');
  try {
    // ONE record: name, support name, email from-name, colour, logo, signature and the portal
    // address arrive together, so the screen can never show half of one store and half of another.
    const d = await API.get('/account/branding');
    const set = (id, v) => { const el = document.getElementById(id); if (el) el.value = v || ''; };
    set('brandName', d.brand_name);
    set('brandSupportName', d.support_name);
    set('brandEmailFrom', d.email_from);
    // The ONE base colour is `primary_color`; `brand_color` is the older accent and stays the
    // fallback so an account that never picked a base still opens on its established colour.
    const base = /^#[0-9a-fA-F]{6}$/.test(d.primary_color || '')
      ? d.primary_color
      : (/^#[0-9a-fA-F]{6}$/.test(d.brand_color || '') ? d.brand_color : '#6366f1');
    set('brandColor', base);
    set('brandColorHex', base);
    set('brandScheme', d.scheme || 'monochromatic');
    set('brandPattern', d.pattern || 'none');
    const grad = document.getElementById('brandGradient');
    if (grad) grad.checked = !!d.gradient;
    paintStyleSwatches(d.style || null);
    renderBrandLogoPreview(d.logo_url || '');
    // The portal address, and WHY the card is inert when the feature is not sold to this workspace.
    set('portalDomain', (d.portal && d.portal.domain) || '');
    const pn = document.getElementById('portalAddressNote');
    if (pn) {
      pn.textContent = d.portal_entitled
        ? ((d.portal && d.portal.url) ? ('Live now at ' + d.portal.url) : 'Not set yet — your clients have no portal address.')
        : 'The client portal is not included in this workspace\u2019s plan, so an address would not open. Ask your provider to add it.';
    }
    const where = document.getElementById('brandWhereList');
    if (where) {
      where.innerHTML = (d.where_it_shows || []).map(function (w) { return '<li>' + escapeHtml(w) + '</li>'; }).join('');
    }
    paintBrandPreview(d);
    refreshBrandStyle();
    loadBrandPreview();
    loadSignatureFields();
    if (status) status.textContent = '';
  } catch (e) {
    if (status) status.textContent = 'Could not load branding: ' + e.message;
  }
}

// The picker and the hex box are two views of ONE value; whichever the operator touches drives the
// other. The hex box is the authority (the server refuses anything but #rrggbb), and an invalid 7th
// keystroke does not repaint the preview with a broken colour.
function syncBrandColourFromPicker() {
  const picker = document.getElementById('brandColor');
  const hex = document.getElementById('brandColorHex');
  if (picker && hex) hex.value = (picker.value || '').toLowerCase();
}
function syncBrandColourFromHex() {
  const picker = document.getElementById('brandColor');
  const hex = document.getElementById('brandColorHex');
  if (picker && hex && /^#[0-9a-fA-F]{6}$/.test(hex.value || '')) picker.value = hex.value.toLowerCase();
}

// THE GENERATED PALETTE, straight from the server (David, 2026-12-05). The console does not
// re-implement the contrast rules: it asks the same generator the public page uses, over the values
// on screen, and draws the answer. One implementation, so the swatches cannot disagree with the page.
let BRAND_PREVIEW_TIMER = null;
async function refreshBrandStyle() {
  const hex = ((document.getElementById('brandColorHex') || {}).value || '').trim();
  if (!/^#[0-9a-fA-F]{6}$/.test(hex)) return;
  const scheme = ((document.getElementById('brandScheme') || {}).value) || 'monochromatic';
  const pattern = ((document.getElementById('brandPattern') || {}).value) || 'none';
  const gradient = !!((document.getElementById('brandGradient') || {}).checked);
  try {
    const d = await API.get('/account/branding?base=' + encodeURIComponent(hex) +
      '&scheme=' + encodeURIComponent(scheme) + '&gradient=' + (gradient ? 'true' : 'false') +
      '&pattern=' + encodeURIComponent(pattern));
    paintStyleSwatches(d.preview || d.style || null);
    paintBrandPreviewError('');
  } catch (e) {
    paintBrandPreviewError(e && e.message ? e.message : 'Could not check that colour.');
  }
}
function paintStyleSwatches(style) {
  const box = document.getElementById('brandStyleSwatches');
  if (!box) return;
  if (!style) { box.textContent = ''; return; }
  const swatch = (label, colour, on) =>
    '<span style="display:inline-flex;align-items:center;gap:6px;border:1px solid var(--border,#e5e7eb);' +
    'border-radius:8px;padding:4px 8px;background:#fff">' +
    '<span style="width:16px;height:16px;border-radius:4px;background:' + escapeHtml(colour) + ';border:1px solid rgba(0,0,0,.12)"></span>' +
    '<span style="font-size:12px">' + escapeHtml(label) + ' <code>' + escapeHtml(colour) + '</code></span></span>';
  box.innerHTML =
    '<span style="font-size:12px;font-weight:600">Generated palette</span>' +
    swatch('Button', style.primary, style.on_primary) +
    swatch('Highlight', style.accent, style.on_accent) +
    swatch('Page', style.bg, style.ink) +
    (style.gradient ? '<span style="font-size:12px">Gradient on</span>' : '') +
    (style.pattern && style.pattern !== 'none' ? '<span style="font-size:12px">Texture: ' + escapeHtml(style.pattern) + '</span>' : '');
}
function paintBrandPreviewError(msg) {
  const box = document.getElementById('brandStyleError');
  if (!box) return;
  box.textContent = msg || '';
  box.style.color = msg ? '#b42318' : '';
}

// The sign-in page, drawn from what is on screen NOW. A rendering of the same three values the server
// paints, not a second copy of the page: no logo means the name in text, never a broken <img>.
function paintBrandPreview(fromServer) {
  const box = document.getElementById('brandLivePreview');
  if (!box) return;
  const val = (id) => {
    const el = document.getElementById(id);
    return (el && el.value) ? el.value.trim() : '';
  };
  const name = val('brandName') || (fromServer && fromServer.brand_name) || 'Your Business';
  const support = val('brandSupportName') || name;
  let colour = val('brandColorHex') || (fromServer && fromServer.primary_color) ||
    (fromServer && fromServer.brand_color) || '#6366f1';
  if (!/^#[0-9a-fA-F]{6}$/.test(colour)) colour = '#6366f1';
  const logo = (fromServer && fromServer.logo_url) || '';
  const logoBox = logo
    ? '<img src="' + escapeHtml(logo) + '" alt="' + escapeHtml(name) + '" style="max-height:56px;max-width:240px;display:block;margin:0 auto">'
    : '<div style="font:700 22px/1.3 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' + escapeHtml(name) + '</div>';
  clearTimeout(BRAND_PREVIEW_TIMER);
  BRAND_PREVIEW_TIMER = setTimeout(refreshBrandStyle, 250);
  box.innerHTML =
    '<div style="padding:34px 22px 26px;text-align:center">' +
      logoBox +
      '<div style="border-top:3px solid ' + colour + ';margin:18px 0 18px"></div>' +
      '<div style="font:600 16px/1.4 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">Sign in to ' + escapeHtml(support) + '</div>' +
      '<div style="font:13.5px/1.6 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#6b7280;margin-top:6px">Enter your email and we will send you a sign-in link.</div>' +
      '<div style="margin-top:16px"><span style="display:inline-block;background:' + colour + ';color:#fff;border-radius:8px;padding:11px 20px;font:600 14px -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif">Email me a link</span></div>' +
    '</div>';
}

// The email this account REALLY sends, fetched from the mail path — never redrawn here.
//
// GET /api/account/branding/preview-body renders the subject and body through the SAME renderer
// every real send uses (template selection, merge fields, branded header, support footer) and
// returns them WITHOUT mailing anything. Before this the pane mirrored `Branding::header_html` in
// JavaScript and printed a made-up body line, so it could describe a message this app never emits
// and could not prove an uploaded logo reached the mail. With the renderer's own output on screen
// there is no second implementation to drift.
function markBrandingUnsaved() {
  const note = document.getElementById('brandPreviewNote');
  if (note) note.textContent = 'Unsaved changes — press Save branding to see them in this preview.';
}

async function loadBrandPreview() {
  const frame = document.getElementById('brandPreviewFrame');
  if (!frame) return;
  const subject = document.getElementById('brandPreviewSubject');
  const note = document.getElementById('brandPreviewNote');
  try {
    const d = await API.get('/account/branding/preview-body');
    // `sandbox=""` on the frame means this markup cannot run a script or reach this document.
    const body = d.html
      ? d.html
      : '<pre style="white-space:pre-wrap;margin:0;font:13.5px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' +
        escapeHtml(d.text || '') + '</pre>';
    frame.srcdoc = '<!doctype html><meta charset="utf-8">' +
      '<body style="margin:0;padding:16px 14px;background:#fff;font:13.5px/1.5 -apple-system,\'Segoe UI\',Roboto,Helvetica,Arial,sans-serif;color:#111827">' +
      body + '</body>';
    if (subject) subject.textContent = d.subject ? ('Subject: ' + d.subject) : '';
    if (note) {
      note.textContent = d.branded
        ? (d.logo_is_own
            ? 'The real message, built from your saved logo, display name and colour.'
            : 'The real message, built from your saved display name and colour.')
        : 'Nothing is branded yet, so this is the header your customers receive today. Set a name or a logo and save to change it.';
    }
  } catch (e) {
    if (subject) subject.textContent = '';
    if (note) note.textContent = 'Could not load the email preview: ' + ((e && e.message) || 'unknown error');
  }
}

// Mail that same message to the operator's OWN address (POST /api/account/branding/preview,
// kanban t_90845bc1). The pane proves what the mailer BUILDS; only a real inbox proves what a
// customer's client RENDERS. No body is sent: the server reads the recipient from the signed-in
// user's own row, so this control can never mail anyone else. The sentence under the preview is the
// SERVER'S `detail`, printed verbatim — never composed here, so the console cannot claim a send the
// backend refused.
async function sendBrandPreviewEmail() {
  const note = document.getElementById('brandPreviewNote');
  const btn = document.querySelector('[data-ops="branding-preview-send"]');
  if (btn) btn.disabled = true;
  if (note) note.textContent = 'Sending a test email to your own address…';
  try {
    const d = await API.post('/account/branding/preview');
    if (note) note.textContent = (d && d.detail) || 'No preview was sent.';
  } catch (e) {
    if (note) note.textContent = 'Could not send the test email: ' + ((e && e.message) || 'unknown error');
  } finally {
    if (btn) btn.disabled = false;
  }
}

function renderBrandLogoPreview(logoPath) {
  const wrap = document.getElementById('brandLogoPreviewWrap');
  if (!wrap) return;
  wrap.innerHTML = logoPath
    ? '<div style="color:var(--text-muted);font-size:12px;margin-bottom:6px">Current logo</div>' +
      '<img src="' + escapeHtml(logoPath) + '" alt="Logo preview" style="max-height:56px;max-width:240px;border:1px solid var(--border,#333);padding:6px;border-radius:6px;background:#fff">'
    : '<div style="color:var(--text-muted);font-size:12px">No logo uploaded.</div>';
  loadBrandPreview();
}

// ── Signature (workspace default, kanban t_b671a0f7) ────────────────────────────────────────
// The panel renders what the SERVER stores (GET /private-email/signature/workspace) and its preview is
// the SERVER's own rendered block, so it cannot describe a signature the mailer would not emit.
async function loadSignatureFields() {
  const box = document.getElementById('sigPreview');
  try {
    const d = await API.get('/private-email/signature/workspace');
    const sig = (d && d.signature) || {};
    const set = (id, v) => { const el = document.getElementById(id); if (el) el.value = v || ''; };
    set('sigName', sig.full_name);
    set('sigTitle', sig.job_title);
    set('sigCompany', sig.company);
    set('sigPhone', sig.phone);
    set('sigLine', sig.line);
    if (box) {
      box.innerHTML = (d && d.html)
        ? '<div style="font-size:11px;color:var(--text-muted);margin-bottom:4px">What goes under every message</div>' +
          '<div style="border:1px solid var(--border,#e5e7eb);border-radius:8px;padding:14px;background:#fff;max-width:360px">' + d.html + '</div>'
        : '<div style="font-size:12px;color:var(--text-muted)">No signature yet. Fill the fields and press Save signature \u2014 it appears under your logo on every message.</div>';
    }
  } catch (e) {
    if (box) box.textContent = 'Could not load the signature: ' + ((e && e.message) || 'unknown error');
  }
}

async function saveSignature() {
  const box = document.getElementById('sigPreview');
  const val = (id) => ((document.getElementById(id) || {}).value || '').trim();
  const payload = {
    full_name: val('sigName'),
    job_title: val('sigTitle'),
    company: val('sigCompany'),
    phone: val('sigPhone'),
    line: val('sigLine'),
  };
  // An all-blank form is a deliberate CLEAR, and the server refuses to treat "nothing was sent" as one.
  // Saying so explicitly is what tells the difference (2026-11-25: a probe with an empty body wiped a
  // workspace signature, which is why the guard exists).
  const allBlank = !payload.full_name && !payload.job_title && !payload.company && !payload.phone && !payload.line;
  if (allBlank) payload.clear = true;
  if (box) box.textContent = 'Saving\u2026';
  try {
    const d = await API.put('/private-email/signature/workspace', payload);
    await loadSignatureFields();
    // The SERVER's sentence, printed verbatim: the console never composes a claim of its own.
    if (box && d && d.detail) {
      const note = document.createElement('div');
      note.style.cssText = 'font-size:12px;color:var(--text-muted);margin-top:8px';
      note.textContent = d.detail;
      box.appendChild(note);
    }
  } catch (e) {
    if (box) box.textContent = 'Could not save the signature: ' + ((e && e.message) || 'unknown error');
  }
}

async function saveBranding() {
  const status = document.getElementById('brandingStatus');
  const val = (id) => ((document.getElementById(id) || {}).value || '').trim();
  const payload = {
    brand_name: val('brandName'),
    support_name: val('brandSupportName'),
    email_from: val('brandEmailFrom'),
    // The base colour is the ONE choice; `brand_color` keeps its established meaning (the
    // email/portal accent) and follows the same value so those surfaces stay branded too.
    primary_color: val('brandColorHex'),
    brand_color: val('brandColorHex'),
    scheme: val('brandScheme') || 'monochromatic',
    gradient: !!((document.getElementById('brandGradient') || {}).checked),
    pattern: val('brandPattern') || 'none',
  };
  // The SAME rule the server applies, checked here first so the operator is told before a round trip:
  // a colour is written into a stylesheet, so it must be exactly #rrggbb.
  if (payload.primary_color && !/^#[0-9a-fA-F]{6}$/.test(payload.primary_color)) {
    if (status) status.textContent = 'The brand colour must be a six-digit hex value such as #de0a07.';
    return;
  }
  try {
    const d = await API.put('/account/branding', payload);
    if (status) status.textContent = (d && d.detail) || 'Branding saved.';
    await loadBrandingTab();
  } catch (e) {
    if (status) status.textContent = 'Could not save: ' + e.message;
  }
}

// The portal address — `portal_hosts`, one row per workspace, the same row the portal is served on.
// The server's sentence is printed verbatim, so the console cannot claim an address it did not store.
async function savePortalAddress() {
  const status = document.getElementById('brandingStatus');
  const domain = ((document.getElementById('portalDomain') || {}).value || '').trim().toLowerCase();
  if (!domain) { if (status) status.textContent = 'Type your domain first, for example yourbusiness.com.'; return; }
  try {
    const d = await API.put('/portal-admin/settings', { domain: domain });
    if (status) status.textContent = (d && d.portal_url)
      ? ('Portal address saved: ' + d.portal_url + '. ' + ((d && d.dns) || ''))
      : 'Portal address saved.';
    await loadBrandingTab();
  } catch (e) {
    if (status) status.textContent = 'Could not save the portal address: ' + e.message;
  }
}

async function uploadBrandingLogo() {
  const status = document.getElementById('brandingStatus');
  const input = document.getElementById('brandLogoFile');
  if (!input || !input.files || !input.files[0]) { if (status) status.textContent = 'Choose an image first.'; return; }
  const file = input.files[0];
  // Shrink anything over the server's ceiling instead of refusing it (2026-12-03): a logo picked
  // from a phone is often bigger than 2 MB, and "that image is 4123456 bytes" is not something a
  // customer can act on. csShrinkImage scales it on a canvas first.
  let toSend = file;
  if (file.size > BRANDING_MAX_BYTES - 65536) {
    if (status) status.textContent = 'Shrinking that image so it fits…';
    try { toSend = await csShrinkImage(file, BRANDING_MAX_BYTES - 65536, 1600); } catch (_) { toSend = null; }
    if (!toSend || toSend.size > BRANDING_MAX_BYTES - 65536) {
      if (status) status.textContent = 'That image could not be shrunk to fit — please choose a smaller one.';
      return;
    }
  }
  const fd = new FormData();
  const logoName = (toSend !== file)
    ? (String(file.name || 'logo').replace(/\.[^.]+$/, '') + '.jpg')
    : (file.name || 'logo');
  fd.append('file', toSend, logoName);
  try {
    const res = await fetch('/api/account/branding/logo', {
      method: 'POST', headers: { 'Authorization': 'Bearer ' + STATE.token }, body: fd,
    });
    if (!res.ok) throw new Error('HTTP ' + res.status);
    const d = await res.json();
    // The server wrote `tenants.logo_url` itself: reload the ONE record instead of echoing a pointer
    // back through the settings document (that two-step write is what the old jsonb path needed).
    await loadBrandingTab();
    if (status) status.textContent = 'Logo uploaded.';
  } catch (e) { if (status) status.textContent = 'Upload failed: ' + e.message; }
}

function removeBrandingLogo() {
  // A destructive control asks in words first (t_f621aa30): removing the logo is visible to every
  // client on the portal and the booking page, so it is not a one-click action.
  confirmThen('Remove the logo from your branding? Your name and colour stay.', async function () {
    const status = document.getElementById('brandingStatus');
    try {
      const res = await fetch('/api/account/branding/logo', {
        method: 'DELETE', headers: { 'Authorization': 'Bearer ' + STATE.token },
      });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      await loadBrandingTab();
      if (status) status.textContent = 'Logo removed. Your name and colour were kept.';
    } catch (e) { if (status) status.textContent = 'Remove failed: ' + e.message; }
  });
}
/* tab registry entry moved out of the base literal */
TAB_RENDERERS['configuration'] = () => {
    let html = pageHeader('Site Configuration', 'SEO, analytics, legal pages, and homepage settings') +
    '<div id="siteConfigForm" style="max-width:900px"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading site settings...</div></div>';
    loadSiteConfig();
    return html;
  };
